//! Deploying without a failed request: the steps in [`machine`], and what they do to the machine.

pub mod check;
pub mod drive;
pub mod kit;
#[cfg(test)]
mod loss_tests;
pub mod machine;
#[cfg(test)]
mod machine_tests;
#[cfg(test)]
mod noise_tests;
pub mod observe;
mod perform;
#[cfg(test)]
pub mod perform_tests;
pub mod route;
pub mod smoke;
#[cfg(test)]
mod watch_tests;

pub use perform::end_overdue;
