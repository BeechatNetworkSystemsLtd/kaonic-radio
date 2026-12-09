//! Fixed-capacity byte buffers for radio frames.
//!
//! A [`Frame`](frame::Frame) holds up to `S` bytes inline, with no allocation, and tracks how
//! many of them are in use. The crate is `no_std`.
//!
//! # Examples
//!
//! ```
//! use kaonic_frame::frame::Frame;
//!
//! let mut frame = Frame::<64>::new();
//! frame.push_data(b"hello").unwrap();
//! frame.push_data(b", radio").unwrap();
//! assert_eq!(frame.as_slice(), b"hello, radio");
//! assert!(frame.push_data(&[0u8; 64]).is_err());
//! ```

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod error;
pub mod frame;
