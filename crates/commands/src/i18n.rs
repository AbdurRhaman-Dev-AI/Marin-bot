use marin_common::Locale;

/// Localized message keys used across Discord command responses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MessageKey {
    GuildOnly,
    PingTitle,
    PingDescription,
    NotImplementedYet,
    MustJoinVoice,
    MustShareVoiceChannel,
    MissingDjPermission,
    MissingAdminPermission,
    MissingVoicePermissions,
}

/// Returns the localized static text for a [`MessageKey`].
pub const fn translate(locale: Locale, key: MessageKey) -> &'static str {
    match locale {
        Locale::En => match key {
            MessageKey::GuildOnly => "This command can only be used inside a Discord server.",
            MessageKey::PingTitle => "Pong!",
            MessageKey::PingDescription => "MARIN BOT is online and responsive.",
            MessageKey::NotImplementedYet => {
                "This command is registered and will be activated once its subsystem is enabled."
            }
            MessageKey::MustJoinVoice => "Please join a voice channel before using this command.",
            MessageKey::MustShareVoiceChannel => {
                "You must be in the same voice channel as MARIN BOT to control playback."
            }
            MessageKey::MissingDjPermission => {
                "You need the DJ role, administrator permission, or to be the track requester."
            }
            MessageKey::MissingAdminPermission => {
                "Only server administrators can use this command."
            }
            MessageKey::MissingVoicePermissions => {
                "MARIN BOT needs View Channel, Connect, and Speak permissions in your voice channel."
            }
        },
        Locale::Bn => match key {
            MessageKey::GuildOnly => "এই কমান্ডটি শুধুমাত্র একটি ডিসকর্ড সার্ভারে ব্যবহার করা যাবে।",
            MessageKey::PingTitle => "পং!",
            MessageKey::PingDescription => "MARIN BOT অনলাইনে আছে এবং দ্রুত সাড়া দিচ্ছে।",
            MessageKey::NotImplementedYet => {
                "এই কমান্ডটি নিবন্ধিত আছে এবং সংশ্লিষ্ট মডিউল চালু হলে সক্রিয় হবে।"
            }
            MessageKey::MustJoinVoice => "এই কমান্ডটি ব্যবহারের আগে অনুগ্রহ করে একটি ভয়েস চ্যানেলে যোগ দিন।",
            MessageKey::MustShareVoiceChannel => {
                "প্লেব্যাক নিয়ন্ত্রণ করতে আপনাকে MARIN BOT-এর একই ভয়েস চ্যানেলে থাকতে হবে।"
            }
            MessageKey::MissingDjPermission => {
                "এই কাজের জন্য আপনার DJ রোল, অ্যাডমিন অনুমতি, অথবা ট্র্যাক রিকোয়েস্টার হতে হবে।"
            }
            MessageKey::MissingAdminPermission => {
                "শুধুমাত্র সার্ভার অ্যাডমিনিস্ট্রেটররা এই কমান্ডটি ব্যবহার করতে পারবেন।"
            }
            MessageKey::MissingVoicePermissions => {
                "MARIN BOT-এর আপনার ভয়েস চ্যানেলে View Channel, Connect এবং Speak অনুমতি প্রয়োজন।"
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translations_are_non_empty_for_all_locales() {
        let keys = [
            MessageKey::GuildOnly,
            MessageKey::PingTitle,
            MessageKey::PingDescription,
            MessageKey::NotImplementedYet,
            MessageKey::MustJoinVoice,
            MessageKey::MustShareVoiceChannel,
            MessageKey::MissingDjPermission,
            MessageKey::MissingAdminPermission,
            MessageKey::MissingVoicePermissions,
        ];
        for key in keys {
            assert_ne!(translate(Locale::En, key), "");
            assert_ne!(translate(Locale::Bn, key), "");
        }
    }
}
