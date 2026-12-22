//! A session on its way between two cores, with the fake claude on both.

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
