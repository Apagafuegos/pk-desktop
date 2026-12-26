//! The text of the app in the language of the user.

use std::collections::HashMap;
use std::sync::OnceLock;

use oriel_services::ServiceError;
use oriel_ui::gpui::SharedString;
pub use oriel_ui::i18n::Message;
use oriel_ui::i18n::{Arg, Locale};

macro_rules! texts {
    ($($name:ident = $key:literal,)*) => {
        /// Text that only the desktop app has. The rest is in [`Message`].
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Text { $($name,)* }
        impl Text {
            const fn key(self) -> &'static str {
                match self { $(Self::$name => $key,)* }
            }
            #[cfg(test)]
            const ALL: &[Self] = &[$(Self::$name,)*];
        }
    };
}

texts! {
    AccountClosed = "account.closed",
    AccountCreate = "account.create",
    AccountEmailNeeded = "account.emailNeeded",
    AccountExists = "account.exists",
    AccountMismatch = "account.mismatch",
    AccountOther = "account.other",
    AccountRepeat = "account.repeat",
    AccountSignedOut = "account.signedOut",
    AccountTooMany = "account.tooMany",
    AccountWeak = "account.weak",
    AccountWorking = "account.working",
    AppFailed = "app.failed",
    AppFolder = "app.folder",
    AppKeepRunning = "app.keepRunning",
    AppOpenWith = "app.openWith",
    AppRunning = "app.running",
    AppSettings = "app.settings",
    AppStillRunning = "app.stillRunning",
    AppTryAgain = "app.tryAgain",
    AppUnlocking = "app.unlocking",
    AskRefuse = "ask.refuse",
    AskTitle = "ask.title",
    AskToo = "ask.too",
    BiometricsAction = "biometrics.action",
    BiometricsAgain = "biometrics.again",
    BiometricsNoKeyring = "biometrics.noKeyring",
    BiometricsNotEnrolled = "biometrics.notEnrolled",
    BiometricsNotInstalled = "biometrics.notInstalled",
    BiometricsNotNow = "biometrics.notNow",
    BiometricsNotRecognized = "biometrics.notRecognized",
    BiometricsOff = "biometrics.off",
    BiometricsOffer = "biometrics.offer",
    BiometricsOnNoPin = "biometrics.onNoPin",
    BiometricsOnPin = "biometrics.onPin",
    BiometricsPin = "biometrics.pin",
    BiometricsPinField = "biometrics.pinField",
    BiometricsPinShort = "biometrics.pinShort",
    BiometricsTurnOff = "biometrics.turnOff",
    BiometricsTurnOn = "biometrics.turnOn",
    BiometricsUnavailable = "biometrics.unavailable",
    BiometricsUsePassword = "biometrics.usePassword",
    BiometricsWaiting = "biometrics.waiting",
    BiometricsWeak = "biometrics.weak",
    BiometricsWrongPin = "biometrics.wrongPin",
    BrowsersBoxed = "browsers.boxed",
    BrowsersCompare = "browsers.compare",
    BrowsersConnect = "browsers.connect",
    BrowsersConnected = "browsers.connected",
    BrowsersDifferent = "browsers.different",
    BrowsersDisconnect = "browsers.disconnect",
    BrowsersExpired = "browsers.expired",
    BrowsersFailed = "browsers.failed",
    BrowsersLastUsed = "browsers.lastUsed",
    BrowsersOther = "browsers.other",
    BrowsersProblem = "browsers.problem",
    BrowsersReinstall = "browsers.reinstall",
    BrowsersRemove = "browsers.remove",
    BrowsersSame = "browsers.same",
    BrowsersTitle = "browsers.title",
    BrowsersTrust = "browsers.trust",
    BrowsersWaiting = "browsers.waiting",
    CopyKey = "copy.key",
    CopyNumber = "copy.number",
    CopyPassword = "copy.password",
    CopyPublicKey = "copy.public_key",
    CopyTotp = "copy.totp",
    CopyUsername = "copy.username",
    EditAddField = "edit.addField",
    EditAddTag = "edit.addTag",
    EditAddWebsite = "edit.addWebsite",
    EditCustomFields = "edit.customFields",
    EditDiscard = "edit.discard",
    EditDiscardConfirm = "edit.discardConfirm",
    EditFavorite = "edit.favorite",
    EditFieldName = "edit.fieldName",
    EditFieldValue = "edit.fieldValue",
    EditFolder = "edit.folder",
    EditKeepEditing = "edit.keepEditing",
    EditKindBoolean = "edit.kind.boolean",
    EditKindHidden = "edit.kind.hidden",
    EditKindText = "edit.kind.text",
    EditName = "edit.name",
    EditNameNeeded = "edit.nameNeeded",
    EditNewTag = "edit.newTag",
    EditNoFolder = "edit.noFolder",
    EditNotPublicKey = "edit.notPublicKey",
    EditRemove = "edit.remove",
    EditReprompt = "edit.reprompt",
    GeneratorAgain = "generator.again",
    GeneratorDigits = "generator.digits",
    GeneratorDone = "generator.done",
    GeneratorLength = "generator.length",
    GeneratorLowercase = "generator.lowercase",
    GeneratorPassphrase = "generator.passphrase",
    GeneratorPassword = "generator.password",
    GeneratorSymbols = "generator.symbols",
    GeneratorTitle = "generator.title",
    GeneratorUppercase = "generator.uppercase",
    GeneratorUse = "generator.use",
    GeneratorWords = "generator.words",
    HotkeyChange = "hotkey.change",
    HotkeyCommand = "hotkey.command",
    HotkeyPress = "hotkey.press",
    HotkeyTaken = "hotkey.taken",
    HotkeyWeak = "hotkey.weak",
    ItemBack = "item.back",
    ItemDeleteConfirm = "item.deleteConfirm",
    ItemEdit = "item.edit",
    ItemNew = "item.new",
    ItemNotFound = "item.notFound",
    ItemOpen = "item.open",
    ItemProtected = "item.protected",
    ItemRestore = "item.restore",
    ItemToTrash = "item.toTrash",
    KeyCtrl = "key.ctrl",
    KeyEnter = "key.enter",
    KeyShift = "key.shift",
    KeySpace = "key.space",
    LauncherFill = "launcher.fill",
    LauncherOpenCopy = "launcher.openCopy",
    LauncherOpened = "launcher.opened",
    LauncherShow = "launcher.show",
    ListNone = "list.none",
    ListUnreadable = "list.unreadable",
    NavAll = "nav.all",
    NavApiKey = "nav.api_key",
    NavFavorites = "nav.favorites",
    NavFolders = "nav.folders",
    NavIdentity = "nav.identity",
    NavLogin = "nav.login",
    NavPaymentCard = "nav.payment_card",
    NavSecureNote = "nav.secure_note",
    NavSshKey = "nav.ssh_key",
    NavTags = "nav.tags",
    NavTrash = "nav.trash",
    QuickSearch = "quick.search",
    SearchEmpty = "search.empty",
    SearchLabel = "search.label",
    SearchNone = "search.none",
    SearchResults = "search.results",
    SetupEmail = "setup.email",
    SetupExpired = "setup.expired",
    SetupInsecureServer = "setup.insecureServer",
    SetupInvalidServer = "setup.invalidServer",
    SetupRecoveryCode = "setup.recoveryCode",
    SetupSecondFactor = "setup.secondFactor",
    SetupServer = "setup.server",
    SetupServerHint = "setup.serverHint",
    SetupSignIn = "setup.signIn",
    SetupSigningIn = "setup.signingIn",
    SetupTotp = "setup.totp",
    SetupUseRecoveryCode = "setup.useRecoveryCode",
    SetupUseTotp = "setup.useTotp",
    SetupWrongCode = "setup.wrongCode",
    SetupWrongPassword = "setup.wrongPassword",
    ValueNo = "value.no",
    ValueYes = "value.yes",
}

type Catalog = HashMap<String, SharedString>;
static TEXTS: OnceLock<(Locale, Catalog)> = OnceLock::new();

fn catalog(locale: Locale) -> Catalog {
    let json = match locale {
        Locale::En => include_str!("../../../locales/en.json"),
        Locale::Es => include_str!("../../../locales/es.json"),
        Locale::De => include_str!("../../../locales/de.json"),
        Locale::Fr => include_str!("../../../locales/fr.json"),
        Locale::Pt => include_str!("../../../locales/pt.json"),
        Locale::It => include_str!("../../../locales/it.json"),
        Locale::Nl => include_str!("../../../locales/nl.json"),
        Locale::Pl => include_str!("../../../locales/pl.json"),
        Locale::Ru => include_str!("../../../locales/ru.json"),
        Locale::Ja => include_str!("../../../locales/ja.json"),
        Locale::Zh => include_str!("../../../locales/zh.json"),
        Locale::Ko => include_str!("../../../locales/ko.json"),
        Locale::Tr => include_str!("../../../locales/tr.json"),
    };
    // A test reads all of them.
    let texts: HashMap<String, String> = serde_json::from_str(json).unwrap_or_default();
    let texts = texts.into_iter();
    texts.map(|(key, text)| (key, text.into())).collect()
}

/// Chooses the language, such as `pt_BR.UTF-8`. English where there is no translation. Only counts
/// before the first text is used.
pub fn load(language: Option<&str>) {
    let locale = language.and_then(Locale::from_tag).unwrap_or_default();
    let _ = TEXTS.set((locale, catalog(locale)));
}

fn texts() -> &'static (Locale, Catalog) {
    TEXTS.get_or_init(|| (Locale::En, catalog(Locale::En)))
}

pub fn t(text: Text) -> SharedString {
    let key = text.key();
    texts().1.get(key).cloned().unwrap_or(key.into())
}

pub fn m(message: Message) -> SharedString {
    message.format(texts().0, &[]).into()
}

/// A text with the name of something in it.
pub fn named(text: Text, name: &str) -> SharedString {
    t(text).replace("{name}", name).into()
}

/// A day as people write it, from seconds since 1970.
pub fn date(seconds: i64) -> String {
    date_in(texts().0, seconds)
}

fn date_in(locale: Locale, seconds: i64) -> String {
    // Howard Hinnant's `civil_from_days`.
    let days = seconds.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    match locale {
        // Not everybody who reads English has the month first, so it has its name.
        Locale::En => {
            let months = "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec";
            let name = usize::try_from(month - 1).ok();
            let name = name.and_then(|it| months.split(' ').nth(it));
            format!("{day} {} {year}", name.unwrap_or_default())
        }
        Locale::Es | Locale::Fr | Locale::Pt | Locale::It => format!("{day:02}/{month:02}/{year}"),
        Locale::De | Locale::Pl | Locale::Ru | Locale::Tr => format!("{day:02}.{month:02}.{year}"),
        Locale::Nl => format!("{day:02}-{month:02}-{year}"),
        Locale::Ja | Locale::Zh => format!("{year}/{month:02}/{day:02}"),
        Locale::Ko => format!("{year}. {month}. {day}."),
    }
}

/// A text with one number in it.
pub fn count(text: Text, count: usize) -> SharedString {
    t(text).replace("{count}", &count.to_string()).into()
}

pub fn seconds(message: Message, seconds: u64) -> SharedString {
    message
        .format(texts().0, &[("seconds", Arg::Count(seconds))])
        .into()
}

pub fn copied(label: &str) -> SharedString {
    Message::ClipboardCopied
        .format(texts().0, &[("label", Arg::Text(label))])
        .into()
}

/// What the user calls a field, by the part of its id before the slash.
pub fn field_label(id: &str) -> SharedString {
    let name = id.split('/').next().unwrap_or(id);
    match name {
        "totp" => m(Message::TotpCode),
        "passkey" => m(Message::ItemTypePasskey),
        "custom" => m(Message::ItemTypeCustomField),
        _ => {
            let text = texts().1.get(&format!("field.{name}"));
            text.cloned().unwrap_or_else(|| name.to_owned().into())
        }
    }
}

/// The same in a form, where the user enters the key and not the code.
pub fn input_label(id: &str) -> SharedString {
    let text = texts().1.get(&format!("field.{id}"));
    text.cloned().unwrap_or_else(|| id.to_owned().into())
}

/// What the user can do about an error.
pub fn error_text(error: ServiceError) -> SharedString {
    match error {
        ServiceError::InvalidServer => t(Text::SetupInvalidServer),
        ServiceError::InsecureServer => t(Text::SetupInsecureServer),
        ServiceError::AuthenticationFailed => m(Message::UnlockWrongPassword),
        ServiceError::TooManyAttempts { .. } => t(Text::AccountTooMany),
        ServiceError::SignInNeeded => m(Message::ErrorSessionExpired),
        ServiceError::SignedOut => t(Text::AccountSignedOut),
        ServiceError::WeakPassword => t(Text::AccountWeak),
        ServiceError::AccountExists => t(Text::AccountExists),
        ServiceError::RegistrationClosed => t(Text::AccountClosed),
        ServiceError::Offline => m(Message::ErrorOffline),
        ServiceError::VaultLocked => m(Message::ErrorVaultLocked),
        ServiceError::NotFound => t(Text::ItemNotFound),
        ServiceError::Damaged => m(Message::ErrorDecryptionFailed),
        ServiceError::AlreadyRunning => t(Text::AppRunning),
        ServiceError::NotRecognized => t(Text::BiometricsNotRecognized),
        ServiceError::NoBiometrics => t(Text::BiometricsUnavailable),
        ServiceError::PasswordNeeded => t(Text::BiometricsAgain),
        ServiceError::ConfirmationNeeded
        | ServiceError::Cancelled
        | ServiceError::Server
        | ServiceError::Storage
        | ServiceError::Stopped => t(Text::AppFailed),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn dates_are_right() {
        assert_eq!(date_in(Locale::En, 0), "1 Jan 1970");
        assert_eq!(date_in(Locale::Ja, 951_782_400), "2000/02/29");
        assert_eq!(date_in(Locale::De, 1_798_243_200), "26.12.2026");
        assert_eq!(date_in(Locale::En, 1_798_243_200), "26 Dec 2026");
    }

    #[test]
    fn every_language_says_everything() {
        let arguments = |text: &str| {
            let names = text.split('{').skip(1);
            let names = names.filter_map(|it| it.split_once('}'));
            names.map(|it| it.0.to_owned()).collect::<BTreeSet<_>>()
        };
        let english = catalog(Locale::En);
        for text in Text::ALL {
            assert!(english.contains_key(text.key()), "{}", text.key());
        }
        for tag in "es de fr pt it nl pl ru ja zh ko tr".split(' ') {
            let other = catalog(Locale::from_tag(tag).unwrap());
            assert_eq!(other.len(), english.len(), "{tag}");
            for (key, text) in &english {
                assert_eq!(arguments(&other[key]), arguments(text), "{tag} {key}");
            }
        }
    }
}
