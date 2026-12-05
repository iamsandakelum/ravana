//! Spec 07 3.14's sweep letting go on a thread of its own.

use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use super::elsewhere;

/// Tells, as it is dropped, the name of the thread that drops it.
struct Told(Sender<Option<String>>);

impl Drop for Told {
    /// Sends the dropping thread's name.
    fn drop(&mut self) {
        let _ = self
            .0
            .send(std::thread::current().name().map(str::to_owned));
    }
}

/// What is let go is dropped on the releasing thread, not the caller's,
/// in the order it was let go.
#[test]
fn objects_let_go_drop_on_their_own_thread() {
    let (tell, heard) = mpsc::channel();
    let (order, ordered) = mpsc::channel();
    for number in 0..3_u8 {
        let told = Told(tell.clone());
        let order = order.clone();
        elsewhere((told, Numbered(number, order)));
    }
    for _ in 0..3 {
        let name = heard
            .recv_timeout(Duration::from_secs(5))
            .expect("nothing was dropped");
        assert_eq!(name.as_deref(), Some("ravana-release"));
    }
    let numbers: Vec<u8> = (0..3)
        .map(|_| ordered.recv_timeout(Duration::from_secs(5)).unwrap())
        .collect();
    assert_eq!(numbers, [0, 1, 2]);
}

/// Sends its number as it is dropped.
struct Numbered(u8, Sender<u8>);

impl Drop for Numbered {
    /// Sends the number.
    fn drop(&mut self) {
        let _ = self.1.send(self.0);
    }
}
