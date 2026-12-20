//! Test-only runner image: accepts Apollo's `serve` argv but never publishes discovery.
#![allow(clippy::empty_loop)]

fn main() {
    loop {
        std::thread::park();
    }
}
