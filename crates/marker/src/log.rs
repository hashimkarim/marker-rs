//! Messages on standard error, as Marker's logger writes them.

const LOGGER: pyext::log::Logger = pyext::log::Logger("marker");

pub fn debug(message: &str) {
    LOGGER.debug(message);
}

pub fn info(message: &str) {
    LOGGER.info(message);
}

pub fn warning(message: &str) {
    LOGGER.warning(message);
}

pub fn error(message: &str) {
    LOGGER.error(message);
}
