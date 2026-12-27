//! A logical task can make several tool calls. Scope the ID to the thread
//! actually dispatching them and restore the caller even on cancellation.
use std::cell::RefCell;

thread_local! {
    static TRACE: RefCell<String> = const { RefCell::new(String::new()) };
    static MACRO: RefCell<String> = const { RefCell::new(String::new()) };
}

pub fn current() -> String {
    TRACE.with_borrow(Clone::clone)
}

pub fn macro_id() -> String {
    MACRO.with_borrow(Clone::clone)
}

// Expanded calls have run-only IDs. Tool logs and macro navigation belong to
// the persisted macro that contains the expanded node.
pub fn macro_location(id: &str) -> (&str, Option<&str>) {
    id.split_once(':')
        .map_or((id, None), |(owner, node)| (owner, Some(node)))
}

pub struct MacroScope(String);
impl Drop for MacroScope {
    fn drop(&mut self) {
        MACRO.replace(std::mem::take(&mut self.0));
    }
}
pub fn enter_macro(id: &str) -> MacroScope {
    MacroScope(MACRO.replace(macro_location(id).0.to_owned()))
}

pub fn with<T>(id: &str, run: impl FnOnce() -> T) -> T {
    struct Reset(String);
    impl Drop for Reset {
        fn drop(&mut self) {
            TRACE.replace(std::mem::take(&mut self.0));
        }
    }
    let _reset = Reset(TRACE.replace(id.to_owned()));
    run()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_scopes_are_thread_local() {
        with("outer", || {
            let _root = enter_macro("a");
            {
                let _nested = enter_macro("b:inline");
                assert_eq!(macro_id(), "b");
            }
            assert_eq!(macro_id(), "a");
            with("inner", || assert_eq!(current(), "inner"));
            assert_eq!(current(), "outer");
            assert!(std::thread::spawn(current).join().unwrap().is_empty());
        });
        assert!(current().is_empty());
        assert!(macro_id().is_empty());
    }
}
