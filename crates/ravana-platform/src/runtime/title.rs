//! The title areas: the game's own title id, read from its manifest, and
//! launching a new game; which runtime features exist; invites, of which
//! none ever arrives offline; and game events, which go nowhere offline.

use std::ffi::{CStr, c_char, c_void};
use std::path::Path;

use super::{Interface, Methods, Object, add_ref, methods, missing, put, text, token};
use crate::com::{E_FAIL, Guid, S_OK};
use crate::lifecycle;
use crate::process::record;

/// The title area's provider.
const TITLE_PROVIDER: Guid = Guid::new(
    0x973a_344e,
    0x24bf,
    0x4d0f,
    [0x84, 0x57, 0x56, 0xc5, 0x34, 0x89, 0x2b, 0x29],
);

/// The title area's interface id.
const TITLE_IID: Guid = Guid::new(
    0x2549_f142,
    0x6419,
    0x4a06,
    [0x97, 0xb5, 0x93, 0x1a, 0xab, 0x7c, 0x2f, 0x34],
);

/// The features area's provider and interface id.
const FEATURES: Guid = Guid::new(
    0x8836_fe87,
    0xedb9,
    0x4fe3,
    [0x8d, 0xad, 0x05, 0xf0, 0xd2, 0xcd, 0x5b, 0x40],
);

/// The invites area's provider and interface id.
const INVITES: Guid = Guid::new(
    0x0651_aae2,
    0x4012,
    0x4077,
    [0xbf, 0x84, 0x8b, 0x90, 0x97, 0x09, 0x0e, 0x2c],
);

/// The events area's provider and interface id.
const EVENTS: Guid = Guid::new(
    0xbbfb_dcc7,
    0xbfe7,
    0x409b,
    [0xa5, 0xca, 0xed, 0xf0, 0x54, 0x96, 0x0b, 0x4d],
);

/// Runtime features by number (`XGameRuntimeFeature`) that are offered:
/// all from 0 to 20 but threads (17); not game streaming (21).
const OFFERED: [u32; 20] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 18, 19, 20,
];

/// The title id of the title record; `None` until the record names one.
pub fn title() -> Option<u32> {
    let id = record::record().title_id;
    (id != 0).then_some(id)
}

/// The store id of the title record; empty until the record names one.
pub fn store_id() -> String {
    record::record().store_id
}

/// `XGameGetXboxTitleId(id out)`.
///
/// # Safety
///
/// `out` is null or room for an id.
unsafe extern "system" fn title_id(_this: *const Object, out: *mut u32) -> i32 {
    let Some(id) = title() else {
        return E_FAIL;
    };
    unsafe { put(out, id) }
}

/// `text` split as Windows splits a command line: whitespace separates,
/// `"` toggles quoting and keeps what it quotes together, `""` is an empty
/// argument, and `'` is ordinary text.
fn split_arguments(text: &str) -> Vec<String> {
    let mut arguments = Vec::new();
    let mut current = String::new();
    let (mut quoted, mut started) = (false, false);
    for character in text.chars() {
        if character == '"' {
            quoted = !quoted;
            started = true;
        } else if character.is_whitespace() && !quoted {
            if started {
                arguments.push(std::mem::take(&mut current));
                started = false;
            }
        } else {
            current.push(character);
            started = true;
        }
    }
    if started {
        arguments.push(current);
    }
    arguments
}

/// Whether the argument `argument` names the file `main`, as given or
/// once made absolute.
fn names_main(argument: &str, main: &Path) -> bool {
    let absolute = |path: &Path| std::path::absolute(path).ok();
    Path::new(argument) == main
        || absolute(Path::new(argument)).is_some_and(|path| Some(path) == absolute(main))
}

/// The arguments a relaunch starts Ravana with: `own`, Ravana's own
/// arguments, up to `--`; the one naming the main image `main` replaced by
/// `exe` when one is asked; then `--` and `args`, split, when they are not
/// blank.
fn relaunch_arguments(own: &[String], main: Option<&Path>, exe: &str, args: &str) -> Vec<String> {
    let mut arguments: Vec<String> = own
        .iter()
        .take_while(|argument| *argument != "--")
        .cloned()
        .collect();
    if !exe.is_empty()
        && let Some(main) = main
        && let Some(named) = arguments
            .iter_mut()
            .find(|argument| names_main(argument, main))
    {
        exe.clone_into(named);
    }
    if !args.trim().is_empty() {
        arguments.push(String::from("--"));
        arguments.extend(split_arguments(args));
    }
    arguments
}

/// `XLaunchNewGame(exe, args, user)`: the title ends as the console ends
/// it, suspended first, and Ravana starts again with the arguments asked.
/// Never returns.
///
/// # Safety
///
/// `exe` and `args` are null or NUL-terminated strings.
unsafe extern "system" fn launch_new_game(
    _this: *const Object,
    exe: *const c_char,
    args: *const c_char,
    _user: *const c_void,
) -> i32 {
    let exe = unsafe { text(exe) }.unwrap_or_default();
    let args = unsafe { text(args) }.unwrap_or_default();
    tracing::info!(target: "runtime", %exe, %args, "the title launches a new game");
    let own: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    let main = record::image_path(record::main_image());
    let arguments = relaunch_arguments(&own, main.as_deref(), &exe, &args);
    lifecycle::end(
        "the title launches a new game",
        Some(Box::new(move || lifecycle::relaunch(&arguments))),
    );
    loop {
        std::thread::park();
    }
}

/// `XGameRuntimeIsFeatureAvailable(feature)`.
extern "system" fn feature_available(_this: *const Object, feature: u32) -> bool {
    OFFERED.contains(&feature)
}

/// `XGameInviteRegisterForEvent(queue, context, callback, token out)`: a
/// token; no invite ever arrives offline.
///
/// # Safety
///
/// `out` is null or room for a token.
unsafe extern "system" fn register_invites(
    _this: *const Object,
    _queue: *const c_void,
    _context: *const c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> i32 {
    unsafe { put(out, token()) }
}

/// `XGameInviteUnregisterForEvent(token, wait)`: done, as nothing ever
/// runs.
extern "system" fn unregister_invites(_this: *const Object, _token: u64, _wait: u8) -> bool {
    true
}

/// `XGameEventWrite(user, service configuration, session, name,
/// dimensions, measurements)`: dropped, its name in the debug log.
///
/// # Safety
///
/// `name` is null or a NUL-terminated string.
unsafe extern "system" fn write_event(
    _this: *const Object,
    _user: *const c_void,
    _configuration: *const c_char,
    _session: *const c_char,
    name: *const c_char,
    _dimensions: *const c_char,
    _measurements: *const c_char,
) -> i32 {
    if !name.is_null() {
        let name = unsafe { CStr::from_ptr(name) }.to_string_lossy();
        tracing::debug!(target: "runtime", %name, "game event dropped");
    }
    S_OK
}

/// The title area's methods.
static TITLE_METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    title_id as *const (),
    launch_new_game as *const (),
]);

/// The features area's methods.
static FEATURES_METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    feature_available as *const (),
]);

/// The invites area's methods.
static INVITES_METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    register_invites as *const (),
    unregister_invites as *const (),
]);

/// The events area's methods.
static EVENTS_METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    write_event as *const (),
]);

/// The title area's object.
static TITLE_OBJECT: Object = Object::new("title", &TITLE_METHODS);

/// The features area's object.
static FEATURES_OBJECT: Object = Object::new("features", &FEATURES_METHODS);

/// The invites area's object.
static INVITATIONS_OBJECT: Object = Object::new("invites", &INVITES_METHODS);

/// The events area's object.
static EVENTS_OBJECT: Object = Object::new("events", &EVENTS_METHODS);

/// The four areas' interfaces.
pub(super) static INTERFACES: &[Interface] = &[
    (TITLE_PROVIDER, TITLE_IID, &TITLE_OBJECT),
    (FEATURES, FEATURES, &FEATURES_OBJECT),
    (INVITES, INVITES, &INVITATIONS_OBJECT),
    (EVENTS, EVENTS, &EVENTS_OBJECT),
];

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        feature_available, register_invites, relaunch_arguments, split_arguments, title_id,
        unregister_invites, write_event,
    };
    use crate::com::{E_FAIL, E_INVALIDARG, S_OK};

    /// Features 0 to 16 and 18 to 20 are offered, app capture (1) and
    /// users (18) among them; threads (17) and game streaming (21) are
    /// not.
    #[test]
    fn features() {
        let this = std::ptr::null();
        for feature in (0..=16).chain(18..=20) {
            assert!(feature_available(this, feature), "{feature}");
        }
        assert!(!feature_available(this, 17));
        assert!(!feature_available(this, 21));
        assert!(!feature_available(this, 99));
    }

    /// Case 8.6.2: an invite registration gives a token other than 0 and
    /// unregistering it is done.
    #[test]
    fn invites() {
        let this = std::ptr::null();
        let none = std::ptr::null();
        let mut token = 0_u64;
        assert_eq!(
            unsafe { register_invites(this, none, none, none, &raw mut token) },
            S_OK
        );
        assert_ne!(token, 0);
        assert!(unregister_invites(this, token, 1));
        let nowhere = std::ptr::null_mut();
        assert_eq!(
            unsafe { register_invites(this, none, none, none, nowhere) },
            E_INVALIDARG
        );
    }

    /// Case 8.6.3: the arguments of a relaunch.
    #[test]
    fn relaunch_arguments_follow_the_title() {
        let own: Vec<String> = [
            "run",
            "G:/game.exe",
            "--execute",
            "--console",
            "series-s",
            "--",
            "-old",
        ]
        .map(String::from)
        .to_vec();
        let main = Path::new("G:/game.exe");
        let same = relaunch_arguments(&own, Some(main), "G:/game.exe", " -config=x  -y ");
        let mut expected = own[..6].to_vec();
        expected.extend([String::from("-config=x"), String::from("-y")]);
        assert_eq!(same, expected);
        let other = relaunch_arguments(&own, Some(main), "G:/other.exe", "  ");
        assert_eq!(other.len(), 5);
        assert_eq!(other[1], "G:/other.exe");
        assert!(!other.contains(&String::from("--")));
        let relative = [String::from("run"), String::from("game.exe")];
        let absolute = std::path::absolute("game.exe").unwrap();
        let args = "--config=\"C:\\Program Files\\game\" \"\" -name=O'Brien -y";
        let moved = relaunch_arguments(&relative, Some(&absolute), "other.exe", args);
        assert_eq!(moved[..2], [String::from("run"), String::from("other.exe")]);
        assert_eq!(
            moved[2..],
            [
                String::from("--"),
                String::from("--config=C:\\Program Files\\game"),
                String::new(),
                String::from("-name=O'Brien"),
                String::from("-y"),
            ]
        );
        assert_eq!(split_arguments("a \"b c\"d"), ["a", "b cd"]);
    }

    /// The title id needs room; without a manifest it is unknown.
    #[test]
    fn title_ids_and_events() {
        let this = std::ptr::null();
        let mut id = 0;
        let result = unsafe { title_id(this, &raw mut id) };
        assert!(result == S_OK || result == E_FAIL);
        let null = std::ptr::null();
        assert_eq!(
            unsafe {
                write_event(
                    this,
                    std::ptr::null(),
                    null,
                    null,
                    c"start".as_ptr(),
                    null,
                    null,
                )
            },
            S_OK
        );
    }
}
