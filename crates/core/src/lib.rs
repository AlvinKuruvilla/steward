//! The events and rules a pull request's state is worked out from.
//!
//! The crate has no access to the network, files or the clock, because it is
//! built without the standard library. That keeps a language model's output from
//! reaching a pull request's state (`docs/design/0001-llm-boundary.md`). CI also
//! checks the crate for a target that has no standard library, so
//! `extern crate std` fails there.

#![no_std]

extern crate alloc;

pub mod model;
pub mod policy;
