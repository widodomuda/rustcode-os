pub mod config;
pub mod net;
pub mod sys;
pub mod ui;

pub const OS_NAME: &str = "RustCodeOS";
pub const OS_VERSION: &str = "0.1.0";
pub const CONFIG_DIR: &str = "/etc/rustcode";
pub const OS_CONF_PATH: &str = "/etc/rustcode/os.conf";
pub const ROTATOR_CONF_PATH: &str = "/etc/rustcode/ip-rotator.conf";
pub const PROXIES_LIST_PATH: &str = "/etc/rustcode/proxies.list";
pub const PRISTINE_DIR: &str = "/opt/rustcode/pristine";
