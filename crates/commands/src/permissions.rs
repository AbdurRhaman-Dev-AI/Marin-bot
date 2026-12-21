use marin_common::{ChannelId, MarinError, UserId};

/// Permission requirement level for a command or interactive player button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionAction {
    Everyone,
    EveryoneInVoice,
    DjOrRequester,
    DjOnly,
    AdminOnly,
}

/// Guild member context evaluated during permission checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberAccess {
    pub user_id: UserId,
    pub is_admin: bool,
    pub has_dj_role: bool,
    pub user_voice_channel: Option<ChannelId>,
    pub bot_voice_channel: Option<ChannelId>,
    pub requester_id: Option<UserId>,
}

/// Required Discord voice channel permissions for MARIN BOT itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BotVoicePermissions {
    pub can_view: bool,
    pub can_connect: bool,
    pub can_speak: bool,
}

/// Validates whether a member is permitted to run an action.
pub fn check_member_permission(
    action: PermissionAction,
    access: &MemberAccess,
) -> Result<(), MarinError> {
    if matches!(action, PermissionAction::Everyone) {
        return Ok(());
    }

    if matches!(action, PermissionAction::AdminOnly) {
        return if access.is_admin {
            Ok(())
        } else {
            Err(MarinError::Forbidden("administrator role required".into()))
        };
    }

    let Some(user_vc) = access.user_voice_channel else {
        return Err(MarinError::Unauthorized(
            "user is not connected to a voice channel".into(),
        ));
    };

    if let Some(bot_vc) = access.bot_voice_channel {
        if bot_vc != user_vc {
            return Err(MarinError::Unauthorized(
                "user is not in the same voice channel as the bot".into(),
            ));
        }
    }

    match action {
        PermissionAction::Everyone | PermissionAction::EveryoneInVoice => Ok(()),
        PermissionAction::DjOrRequester => {
            if access.is_admin || access.has_dj_role || access.requester_id == Some(access.user_id)
            {
                Ok(())
            } else {
                Err(MarinError::Forbidden(
                    "DJ role, admin, or track requester required".into(),
                ))
            }
        }
        PermissionAction::DjOnly => {
            if access.is_admin || access.has_dj_role {
                Ok(())
            } else {
                Err(MarinError::Forbidden("DJ role or admin required".into()))
            }
        }
        PermissionAction::AdminOnly => unreachable!("handled above"),
    }
}

/// Validates that MARIN BOT has the minimum required voice channel permissions.
pub fn check_bot_voice_permissions(perms: &BotVoicePermissions) -> Result<(), MarinError> {
    if !perms.can_view || !perms.can_connect || !perms.can_speak {
        let mut missing = Vec::new();
        if !perms.can_view {
            missing.push("VIEW_CHANNEL");
        }
        if !perms.can_connect {
            missing.push("CONNECT");
        }
        if !perms.can_speak {
            missing.push("SPEAK");
        }
        return Err(MarinError::VoiceConnection(format!(
            "missing bot voice permissions: {}",
            missing.join(", ")
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_member() -> MemberAccess {
        MemberAccess {
            user_id: UserId::from(10),
            is_admin: false,
            has_dj_role: false,
            user_voice_channel: Some(ChannelId::from(100)),
            bot_voice_channel: Some(ChannelId::from(100)),
            requester_id: Some(UserId::from(20)),
        }
    }

    #[test]
    fn everyone_and_admin_checks() {
        let mut member = base_member();
        member.user_voice_channel = None;
        assert!(check_member_permission(PermissionAction::Everyone, &member).is_ok());
        assert!(check_member_permission(PermissionAction::AdminOnly, &member).is_err());

        member.is_admin = true;
        assert!(check_member_permission(PermissionAction::AdminOnly, &member).is_ok());
    }

    #[test]
    fn voice_channel_presence_and_matching_enforced() {
        let mut member = base_member();
        member.user_voice_channel = None;
        assert!(check_member_permission(PermissionAction::EveryoneInVoice, &member).is_err());

        member.user_voice_channel = Some(ChannelId::from(200));
        assert!(check_member_permission(PermissionAction::EveryoneInVoice, &member).is_err());

        member.user_voice_channel = Some(ChannelId::from(100));
        assert!(check_member_permission(PermissionAction::EveryoneInVoice, &member).is_ok());
    }

    #[test]
    fn dj_and_requester_permissions() {
        let mut member = base_member();
        assert!(check_member_permission(PermissionAction::DjOrRequester, &member).is_err());
        assert!(check_member_permission(PermissionAction::DjOnly, &member).is_err());

        member.requester_id = Some(member.user_id);
        assert!(check_member_permission(PermissionAction::DjOrRequester, &member).is_ok());
        assert!(check_member_permission(PermissionAction::DjOnly, &member).is_err());

        member.requester_id = Some(UserId::from(20));
        member.has_dj_role = true;
        assert!(check_member_permission(PermissionAction::DjOrRequester, &member).is_ok());
        assert!(check_member_permission(PermissionAction::DjOnly, &member).is_ok());

        member.has_dj_role = false;
        member.is_admin = true;
        assert!(check_member_permission(PermissionAction::DjOnly, &member).is_ok());
    }

    #[test]
    fn bot_voice_permissions_validation() {
        let ok = BotVoicePermissions {
            can_view: true,
            can_connect: true,
            can_speak: true,
        };
        assert!(check_bot_voice_permissions(&ok).is_ok());

        let missing_speak = BotVoicePermissions {
            can_view: true,
            can_connect: true,
            can_speak: false,
        };
        assert!(check_bot_voice_permissions(&missing_speak).is_err());
    }
}
