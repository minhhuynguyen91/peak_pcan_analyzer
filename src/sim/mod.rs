//! Software-only bus simulation.
//!
//! The core is deliberately synchronous and independent of the GUI, script
//! engine, and Control API. A separate service will drive it with a clock.

pub mod bus;
pub mod service;
