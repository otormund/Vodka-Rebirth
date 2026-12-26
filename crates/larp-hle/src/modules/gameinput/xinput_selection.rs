//! Select a process-lifetime XInput lane exactly once, without doing I/O
//! on the poll path. Platform DLL resolution belongs to the caller.
use std::io;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lane { System, Vise }

pub(super) struct Dispatch<T>(OnceLock<(Lane, io::Result<T>)>);

impl<T> Dispatch<T> {
    pub(super) const fn new() -> Self { Self(OnceLock::new()) }

    /// Only the initializer of the chosen lane may run its loader. A failed
    /// resolution is terminal for this process; never try an alternate DLL.
    pub(super) fn select(&self, lane: Lane, load: impl FnOnce() -> io::Result<T>) -> io::Result<&T> {
        let mut initialized=false;
        let (selected,result)=self.0.get_or_init(||{
            initialized=true;
            (lane, load())
        });
        // System selection is idempotent; VISE startup is a one-shot
        // authorization and cannot be repeated with another proxy path.
        if *selected!=lane || (lane==Lane::Vise && !initialized) {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists,"XInput lane was already selected"));
        }
        result.as_ref().map_err(|e|io::Error::new(e.kind(),e.to_string()))
    }

    pub(super) fn current(&self, load_system: impl FnOnce() -> io::Result<T>) -> Option<&T> {
        self.0.get_or_init(||(Lane::System, load_system())).1.as_ref().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{atomic::{AtomicUsize, Ordering}, mpsc};

    #[test]
    fn lazy_system_loads_exactly_once_and_remains_the_default() {
        let dispatch=Dispatch::<u32>::new();
        let loads=AtomicUsize::new(0);
        let load=|| {loads.fetch_add(1,Ordering::Relaxed);Ok(11)};
        assert_eq!(dispatch.current(load),Some(&11));
        for _ in 0..1000 {assert_eq!(dispatch.current(|| panic!("no repeated load")),Some(&11));}
        assert_eq!(dispatch.select(Lane::System,|| panic!("already system")).unwrap(),&11);
        assert!(dispatch.select(Lane::Vise,|| panic!("must never load alternative after system")).is_err());
        assert_eq!(loads.load(Ordering::Relaxed),1);
    }

    #[test]
    fn authorized_vise_is_bound_once_before_first_query_without_system_fallback() {
        let dispatch=Dispatch::<u32>::new();
        assert_eq!(dispatch.select(Lane::Vise,||Ok(22)).unwrap(),&22);
        assert_eq!(dispatch.current(||panic!("VISE lane must not open system directly")),Some(&22));
        assert!(dispatch.select(Lane::System,||panic!("cannot change lane")).is_err());
        assert!(dispatch.select(Lane::Vise,||panic!("do not load again")).is_err());
    }

    #[test]
    fn resolution_failure_sticks_and_never_runs_alternate_path() {
        for lane in [Lane::System,Lane::Vise] {
            let dispatch=Dispatch::<u32>::new();
            let error=dispatch.select(lane,||Err(io::Error::new(io::ErrorKind::NotFound,"synthetic API absent"))).unwrap_err();
            assert_eq!(error.kind(),io::ErrorKind::NotFound);
            assert_eq!(dispatch.current(||panic!("no fallback DLL")),None);
            let other=if lane==Lane::Vise {Lane::System}else{Lane::Vise};
            assert!(dispatch.select(other,||panic!("no second attempt")).is_err());
        }
    }

    #[test]
    fn competing_selection_never_executes_both_loader_callbacks() {
        let dispatch=Dispatch::<u32>::new();
        let (entered_tx,entered_rx)=mpsc::channel();
        let (resume_tx,resume_rx)=mpsc::channel();
        std::thread::scope(|scope| {
            let selection=&dispatch;
            let first=scope.spawn(move ||selection.select(Lane::System,||{
                entered_tx.send(()).unwrap();
                resume_rx.recv().unwrap();
                Ok(11)
            }));
            entered_rx.recv().unwrap();
            let second=scope.spawn(||dispatch.select(Lane::Vise,||panic!("proxy must never run")));
            resume_tx.send(()).unwrap();
            assert_eq!(first.join().unwrap().unwrap(),&11);
            assert!(second.join().unwrap().is_err());
        });
        assert_eq!(dispatch.current(||panic!("no more loads")),Some(&11));
    }
}
