// Vendored from baken-export (https://github.com/M-Igashi/baken), commit
// 7efa66085d209f9f44bd231ce63d05a2a88a8e18, crates/baken-export/src/pdb/.
// Copyright (c) 2025 Jesse Pinkman (JPHFA). MIT License; see
// THIRD_PARTY_NOTICES.md. Local changes: removed dependencies on the rest of
// baken-export (layout root, My Tag defaults, fixture-based tests).

//! `export.pdb` and `exportExt.pdb` (DeviceSQL) writer.

pub mod fixed;
pub mod page;
pub mod read;
pub mod rows;
pub mod string;
pub mod writer;

pub use fixed::Preferences;
pub use read::PlayerHistory;
pub use rows::MyTag;
pub use writer::{write, write_ext, Export, ExportPlaylist, RowTooLarge};
