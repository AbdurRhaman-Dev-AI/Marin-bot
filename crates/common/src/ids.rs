use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

macro_rules! snowflake_id {
    ($name:ident, $doc:expr) => {
        #[doc = $doc]
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub u64);

        impl $name {
            pub const fn get(self) -> u64 {
                self.0
            }
        }

        impl From<u64> for $name {
            fn from(value: u64) -> Self {
                Self(value)
            }
        }

        impl From<$name> for u64 {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
    };
}

snowflake_id!(GuildId, "Unique Discord guild (server) identifier.");
snowflake_id!(ChannelId, "Unique Discord channel identifier.");
snowflake_id!(UserId, "Unique Discord user identifier.");
snowflake_id!(MessageId, "Unique Discord message identifier.");

/// Unique internal identifier for a queued or stored track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TrackId(pub Uuid);

impl TrackId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for TrackId {
    fn default() -> Self {
        Self::new()
    }
}

impl From<Uuid> for TrackId {
    fn from(value: Uuid) -> Self {
        Self(value)
    }
}

impl fmt::Display for TrackId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Unique internal identifier for a saved playlist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PlaylistId(pub Uuid);

impl PlaylistId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for PlaylistId {
    fn default() -> Self {
        Self::new()
    }
}

impl From<Uuid> for PlaylistId {
    fn from(value: Uuid) -> Self {
        Self(value)
    }
}

impl fmt::Display for PlaylistId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snowflake_roundtrip_and_display() {
        let guild = GuildId::from(123_456_789_u64);
        assert_eq!(guild.get(), 123_456_789);
        assert_eq!(u64::from(guild), 123_456_789);
        assert_eq!(guild.to_string(), "123456789");

        let json = serde_json::to_string(&guild).expect("serialize GuildId");
        assert_eq!(json, "123456789");
        let parsed: GuildId = serde_json::from_str(&json).expect("deserialize GuildId");
        assert_eq!(parsed, guild);
    }

    #[test]
    fn uuid_ids_are_unique() {
        assert_ne!(TrackId::new(), TrackId::new());
        assert_ne!(PlaylistId::new(), PlaylistId::new());
    }
}
