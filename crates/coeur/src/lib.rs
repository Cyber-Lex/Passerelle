//! Cœur de Passerelle : ni réseau, ni interface.
#![forbid(unsafe_code)]

pub mod archive;
pub mod coloration;
pub mod imports;
pub mod recherche;
pub mod session;
pub mod stockage;

pub use session::{Invalid, Session};
