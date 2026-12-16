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

/// Negotiable range: `1.0` is the frozen deterministic contract; `1.1` adds execution selection.
pub const PROTOCOL_RANGE: Range = Range {
    major: 1,
    min_minor: 0,
    max_minor: 1,
};

/// Minor version that enables per-run execution selection and the versioned snapshot.
pub const EXECUTION_MINOR: u16 = 1;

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

pub fn negotiate_range(client: Range, server: Range) -> Result<Version, NegotiationError> {
    if client.major != server.major {
        return Err(NegotiationError::MajorIncompatible);
    }
    let min_minor = client.min_minor.max(server.min_minor);
    let max_minor = client.max_minor.min(server.max_minor);
    if min_minor > max_minor {
        return Err(NegotiationError::MinorUnsupported);
    }
    Ok(Version {
        major: client.major,
        minor: max_minor,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NegotiationError {
    MajorIncompatible,
    MinorUnsupported,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiate_range_selects_highest_common_minor() {
        let client = Range {
            major: 1,
            min_minor: 0,
            max_minor: 2,
        };
        let server = Range {
            major: 1,
            min_minor: 1,
            max_minor: 3,
        };
        let v = negotiate_range(client, server).unwrap();
        assert_eq!(v, Version { major: 1, minor: 2 });
    }

    #[test]
    fn negotiate_range_disjoint_minor_ranges_rejected() {
        let client = Range {
            major: 1,
            min_minor: 0,
            max_minor: 1,
        };
        let server = Range {
            major: 1,
            min_minor: 3,
            max_minor: 4,
        };
        assert_eq!(
            negotiate_range(client, server),
            Err(NegotiationError::MinorUnsupported)
        );
    }

    #[test]
    fn negotiate_range_major_mismatch_rejected() {
        let client = Range {
            major: 2,
            min_minor: 0,
            max_minor: 0,
        };
        let server = PROTOCOL_RANGE;
        assert_eq!(
            negotiate_range(client, server),
            Err(NegotiationError::MajorIncompatible)
        );
    }
}
