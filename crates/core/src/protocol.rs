use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub major: u16,
    pub minor: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Range {
    pub major: u16,
    pub min_minor: u16,
    pub max_minor: u16,
}

pub const PROTOCOL_VERSION: Version = Version { major: 1, minor: 0 };

pub const PROTOCOL_RANGE: Range = Range {
    major: 1,
    min_minor: 0,
    max_minor: 0,
};

pub fn negotiate(client: Version, supported: Range) -> Result<Version, NegotiationError> {
    if client.major != supported.major {
        return Err(NegotiationError::MajorIncompatible);
    }
    if client.minor < supported.min_minor || client.minor > supported.max_minor {
        return Err(NegotiationError::MinorUnsupported);
    }
    let selected_minor = client
        .minor
        .max(supported.min_minor)
        .min(supported.max_minor);
    Ok(Version {
        major: supported.major,
        minor: selected_minor,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NegotiationError {
    MajorIncompatible,
    MinorUnsupported,
}
