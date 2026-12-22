//! A session on its way between two cores, with the fake claude on both.

#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

#[path = "../common/mod.rs"]
mod common;
#[path = "../common/pair.rs"]
mod pair;

mod failing;
mod lab;
mod recovering;
mod refused;
mod there;
mod waiting;
