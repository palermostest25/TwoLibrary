//! Pioneer device formats.
//!
//! * [`pdb`] — legacy Device Library writer (`export.pdb`, `exportExt.pdb`),
//!   vendored from baken-export (MIT).
//! * [`anlz`] — strict ANLZ reader, used to validate analysis files that are
//!   reused in place.
//! * [`verify`] — reads a written `export.pdb` back with an independent
//!   parser (rekordcrate, MPL-2.0) and compares it with the intended model.
//! * [`profiles`] — dated hardware profiles; claims are labelled with their
//!   evidence level.

pub mod anlz;
#[allow(clippy::all)]
pub mod pdb;
pub mod profiles;
pub mod verify;
