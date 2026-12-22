//! The iPhones paired with this PC: the link they reach it over, and what they are told.

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "phones are told once the link is joined to it")
)]
mod cards;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "phones are told once the link is joined to it")
)]
mod push;
