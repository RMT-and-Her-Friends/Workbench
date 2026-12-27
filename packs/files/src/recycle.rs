//! Ask the shell to recycle a single path. Veto callbacks for a permanent
//! delete, and require the shell to return an item in the recycle bin.
use crate::manage::{Snapshot, check_recycle};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use windows::{
    Win32::{
        Foundation::E_ABORT,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        UI::Shell::{
            FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_NORECURSION, FOF_SILENT, FOFX_EARLYFAILURE,
            FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IFileOperationProgressSink,
            IFileOperationProgressSink_Impl, IShellItem, SHCreateItemFromParsingName,
            TSF_DELETE_RECYCLE_IF_POSSIBLE,
        },
    },
    core::{HRESULT, HSTRING, PCWSTR, Ref, Result, implement},
};

const FAILED: &str = "无法移入 Windows 回收站，请检查路径和系统设置。";

pub(super) fn send(
    path: &Path,
    original: Snapshot,
    cancelled: &Arc<AtomicBool>,
) -> std::result::Result<(), String> {
    let name = HSTRING::from(path.as_os_str());
    let done = Arc::new(AtomicBool::new(false));
    // SAFETY: initialize COM on this worker and drop every interface before
    // the matching uninitialize. PerformOperations is synchronous.
    let result = unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|_| FAILED)?;
        let result = (|| -> Result<bool> {
            let operation: IFileOperation =
                CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
            operation.SetOperationFlags(
                FOFX_RECYCLEONDELETE
                    | FOFX_EARLYFAILURE
                    | FOF_NOERRORUI
                    | FOF_SILENT
                    | FOF_NOCONFIRMATION
                    | FOF_NORECURSION,
            )?;
            let item: IShellItem = SHCreateItemFromParsingName(&name, None)?;
            let guard: IFileOperationProgressSink = RecycleOnly {
                path: path.to_owned(),
                original,
                cancelled: cancelled.clone(),
                done: done.clone(),
            }
            .into();
            operation.DeleteItem(&item, &guard)?;
            if cancelled.load(Ordering::Acquire) {
                return Err(E_ABORT.into());
            }
            operation.PerformOperations()?;
            Ok(!operation.GetAnyOperationsAborted()?.as_bool())
        })();
        CoUninitialize();
        result
    };
    rmt_local_path::check(cancelled)?;
    if matches!(result, Ok(true)) && done.load(Ordering::Acquire) {
        Ok(())
    } else {
        Err(FAILED.into())
    }
}

#[implement(IFileOperationProgressSink)]
struct RecycleOnly {
    path: PathBuf,
    original: Snapshot,
    cancelled: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
}

macro_rules! unused_callbacks {
    ($($name:ident($($arg:ty),*);)*) => {$(
        fn $name(&self, $(_: $arg),*) -> Result<()> { Ok(()) }
    )*};
}

impl IFileOperationProgressSink_Impl for RecycleOnly_Impl {
    fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> Result<()> {
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0
            || check_recycle(&self.path, &self.cancelled) != Ok(self.original)
            || self.cancelled.load(Ordering::Acquire)
        {
            return Err(E_ABORT.into());
        }
        Ok(())
    }
    fn PostDeleteItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        status: HRESULT,
        recycled: Ref<IShellItem>,
    ) -> Result<()> {
        status.ok()?;
        recycled.ok()?;
        self.done.store(true, Ordering::Release);
        Ok(())
    }
    unused_callbacks! {
        StartOperations(); FinishOperations(HRESULT);
        PreRenameItem(u32, Ref<IShellItem>, &PCWSTR);
        PostRenameItem(u32, Ref<IShellItem>, &PCWSTR, HRESULT, Ref<IShellItem>);
        PreMoveItem(u32, Ref<IShellItem>, Ref<IShellItem>, &PCWSTR);
        PostMoveItem(u32, Ref<IShellItem>, Ref<IShellItem>, &PCWSTR, HRESULT, Ref<IShellItem>);
        PreCopyItem(u32, Ref<IShellItem>, Ref<IShellItem>, &PCWSTR);
        PostCopyItem(u32, Ref<IShellItem>, Ref<IShellItem>, &PCWSTR, HRESULT, Ref<IShellItem>);
        PreNewItem(u32, Ref<IShellItem>, &PCWSTR);
        PostNewItem(u32, Ref<IShellItem>, &PCWSTR, &PCWSTR, u32, HRESULT, Ref<IShellItem>);
        UpdateProgress(u32, u32); ResetTimer(); PauseTimer(); ResumeTimer();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_checks_the_real_stop_signal_and_original_identity() {
        crate::tests::isolated(|root| {
            let path = root.join("target.txt");
            std::fs::write(&path, b"one").unwrap();
            let cancelled = Arc::new(AtomicBool::new(false));
            let original = check_recycle(&path, &cancelled).unwrap();
            let guard: IFileOperationProgressSink = RecycleOnly {
                path: path.clone(),
                original,
                cancelled: cancelled.clone(),
                done: Arc::default(),
            }
            .into();
            let flag = TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32;
            // SAFETY: directly invoke our sink without a shell file operation.
            let allows = || unsafe { guard.PreDeleteItem(flag, None).is_ok() };
            assert!(allows());
            cancelled.store(true, Ordering::Release);
            assert!(!allows());
            cancelled.store(false, Ordering::Release);
            std::fs::rename(&path, root.join("saved.txt")).unwrap();
            std::fs::write(&path, b"two").unwrap();
            assert!(!allows());
            assert_eq!(std::fs::read(&path).unwrap(), b"two");
        });
    }

    #[test]
    fn guard_rejects_permanent_deletion_and_rechecks_changed_directories() {
        crate::tests::isolated(|root| {
            let done = Arc::new(AtomicBool::new(false));
            let guard: IFileOperationProgressSink = RecycleOnly {
                path: root.to_owned(),
                original: check_recycle(root, &AtomicBool::new(false)).unwrap(),
                cancelled: Arc::default(),
                done: done.clone(),
            }
            .into();
            let flag = TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32;
            // SAFETY: calls our own sink directly. No shell file operation is queued.
            unsafe {
                assert!(guard.PreDeleteItem(0, None).is_err());
                assert!(guard.PreDeleteItem(flag, None).is_ok());
                std::fs::write(root.join("keep.txt"), b"keep").unwrap();
                assert!(guard.PreDeleteItem(flag, None).is_err());
                assert!(guard.PostDeleteItem(flag, None, HRESULT(0), None).is_err());
            }
            assert!(!done.load(Ordering::Acquire));
        });
    }
}
