pub(crate) mod authz;
pub(crate) mod domain;
pub(crate) mod page;
pub(crate) mod profile;
pub(crate) mod settings;
pub(crate) mod ssh;
pub(crate) mod version;

pub(crate) type Result<T> = std::result::Result<T, String>;
