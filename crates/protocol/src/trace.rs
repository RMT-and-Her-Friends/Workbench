//! Shared trace context for the host and native services. A logical task can make several tool calls. Scope the ID to the thread
//! actually dispatching them and restore the caller even on cancellation.
use std::cell::RefCell;

thread_local! {
    static TRACE: RefCell<String> = const { RefCell::new(String::new()) };
    static SCOPE: RefCell<String> = const { RefCell::new(String::new()) };
}

pub fn current() -> String {
    TRACE.with_borrow(Clone::clone)
}

pub fn scope() -> String {
    SCOPE.with_borrow(Clone::clone)
}

pub struct Scope(String);
impl Drop for Scope {
    fn drop(&mut self) {
        SCOPE.replace(std::mem::take(&mut self.0));
    }
}
pub fn enter_scope(id: &str) -> Scope {
    Scope(SCOPE.replace(id.to_owned()))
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
            let _root = enter_scope("a");
            {
                let _nested = enter_scope("b:inline");
                assert_eq!(scope(), "b:inline");
            }
            assert_eq!(scope(), "a");
            with("inner", || assert_eq!(current(), "inner"));
            assert_eq!(current(), "outer");
            assert!(std::thread::spawn(current).join().unwrap().is_empty());
        });
        assert!(current().is_empty());
        assert!(scope().is_empty());
    }
}
