use core::fmt;

use async_channel::Sender;
use lighttracker_app::{DesktopBusState, MediaControlsPort, Message, NowPlayingSnapshot};

#[cfg(target_os = "linux")]
use core::cell::{Cell, RefCell};
#[cfg(target_os = "linux")]
use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::path::Path;
#[cfg(target_os = "linux")]
use std::rc::Rc;

#[cfg(target_os = "linux")]
use gio::prelude::ToVariant;
#[cfg(target_os = "linux")]
use lighttracker_app::MediaKeyIntent;
#[cfg(target_os = "linux")]
use lighttracker_engine::SUPPORTED_MEDIA_TYPES;

// Flatpak-permitted well-known name. Keep `pub const` on one line: `test/flatpak.test.ts` text-matches it.
pub const DEFAULT_MPRIS_BUS_NAME: &str = "org.mpris.MediaPlayer2.io.github.lehonti.LightTracker";

#[cfg(target_os = "linux")]
const MPRIS_OBJECT_PATH: &str = "/org/mpris/MediaPlayer2";
#[cfg(target_os = "linux")]
const MPRIS_ROOT_IFACE: &str = "org.mpris.MediaPlayer2";
#[cfg(target_os = "linux")]
const MPRIS_PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";
#[cfg(target_os = "linux")]
const DBUS_PROPERTIES_IFACE: &str = "org.freedesktop.DBus.Properties";

#[cfg(target_os = "linux")]
const MPRIS_XML: &str = r#"
<node>
  <interface name="org.mpris.MediaPlayer2">
    <method name="Raise"/>
    <method name="Quit"/>
    <property name="CanQuit" type="b" access="read"/>
    <property name="CanRaise" type="b" access="read"/>
    <property name="HasTrackList" type="b" access="read"/>
    <property name="Identity" type="s" access="read"/>
    <property name="DesktopEntry" type="s" access="read"/>
    <property name="SupportedUriSchemes" type="as" access="read"/>
    <property name="SupportedMimeTypes" type="as" access="read"/>
  </interface>
  <interface name="org.mpris.MediaPlayer2.Player">
    <method name="Next"/>
    <method name="Previous"/>
    <method name="Pause"/>
    <method name="PlayPause"/>
    <method name="Stop"/>
    <method name="Play"/>
    <method name="Seek">
      <arg direction="in" name="Offset" type="x"/>
    </method>
    <method name="SetPosition">
      <arg direction="in" name="TrackId" type="o"/>
      <arg direction="in" name="Position" type="x"/>
    </method>
    <property name="PlaybackStatus" type="s" access="read"/>
    <property name="Metadata" type="a{sv}" access="read"/>
    <property name="Position" type="x" access="read"/>
    <property name="CanGoNext" type="b" access="read"/>
    <property name="CanGoPrevious" type="b" access="read"/>
    <property name="CanPlay" type="b" access="read"/>
    <property name="CanPause" type="b" access="read"/>
    <property name="CanSeek" type="b" access="read"/>
    <property name="CanControl" type="b" access="read"/>
  </interface>
</node>
"#;

#[must_use]
fn has_session_bus() -> bool {
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some_and(|v| !v.is_empty()) {
            return true;
        }
        std::env::var_os("XDG_RUNTIME_DIR").is_some_and(|dir| Path::new(&dir).join("bus").exists())
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

#[cfg(target_os = "linux")]
fn empty_snapshot() -> NowPlayingSnapshot {
    NowPlayingSnapshot {
        title: None,
        playing: false,
        can_play: false,
        can_pause: false,
        can_next: false,
        can_previous: false,
        position_secs: 0.0,
        duration_secs: 0.0,
    }
}

#[cfg(target_os = "linux")]
#[expect(
    clippy::as_conversions,
    reason = "finite non-negative seconds clamped into i64 microsecond range for MPRIS2 Position/mpris:length"
)]
fn secs_to_micros(secs: f64) -> i64 {
    if !secs.is_finite() || secs <= 0.0 {
        return 0;
    }
    let scaled = (secs * 1_000_000.0).min(9_000_000_000_000_000.0);
    scaled as i64
}

#[cfg(target_os = "linux")]
fn playback_status_str(snap: &NowPlayingSnapshot) -> &'static str {
    if snap.playing {
        "Playing"
    } else if snap.title.is_some() {
        "Paused"
    } else {
        "Stopped"
    }
}

#[cfg(target_os = "linux")]
fn build_metadata_variant(snap: &NowPlayingSnapshot) -> glib::Variant {
    let mut dict = HashMap::new();
    if let Some(ref title) = snap.title {
        if let Ok(track_id) =
            glib::variant::ObjectPath::try_from("/io/github/lehonti/LightTracker/track/current")
        {
            dict.insert(String::from("mpris:trackid"), track_id.to_variant());
        }
        dict.insert(String::from("xesam:title"), title.as_str().to_variant());
        dict.insert(
            String::from("mpris:length"),
            secs_to_micros(snap.duration_secs).to_variant(),
        );
    }
    dict.to_variant()
}

#[cfg(target_os = "linux")]
fn read_root_property(name: &str) -> glib::Variant {
    match name {
        "CanQuit" | "CanRaise" | "HasTrackList" => false.to_variant(),
        "Identity" => "LightTracker".to_variant(),
        "DesktopEntry" => "io.github.lehonti.LightTracker".to_variant(),
        "SupportedUriSchemes" => vec!["file"].to_variant(),
        "SupportedMimeTypes" => SUPPORTED_MEDIA_TYPES.to_vec().to_variant(),
        _ => "".to_variant(),
    }
}

#[cfg(target_os = "linux")]
fn read_player_property(snap: &NowPlayingSnapshot, name: &str) -> glib::Variant {
    match name {
        "PlaybackStatus" => playback_status_str(snap).to_variant(),
        "Metadata" => build_metadata_variant(snap),
        "Position" => secs_to_micros(snap.position_secs).to_variant(),
        "CanGoNext" => snap.can_next.to_variant(),
        "CanGoPrevious" => snap.can_previous.to_variant(),
        "CanPlay" => snap.can_play.to_variant(),
        "CanPause" => snap.can_pause.to_variant(),
        "CanSeek" | "CanControl" => true.to_variant(),
        _ => "".to_variant(),
    }
}

#[cfg(target_os = "linux")]
#[expect(
    clippy::as_conversions,
    reason = "MPRIS2 Seek/SetPosition microsecond i64 offset converts cleanly to f64 seconds"
)]
fn decode_player_method(method: &str, params: &glib::Variant) -> Option<MediaKeyIntent> {
    match method {
        "Play" => Some(MediaKeyIntent::Play),
        "Pause" => Some(MediaKeyIntent::Pause),
        "PlayPause" => Some(MediaKeyIntent::PlayPause),
        "Stop" => Some(MediaKeyIntent::Stop),
        "Next" => Some(MediaKeyIntent::Next),
        "Previous" => Some(MediaKeyIntent::Previous),
        "Seek" => params
            .child_value(0)
            .get::<i64>()
            .map(|us| MediaKeyIntent::SeekBySeconds((us as f64) / 1_000_000.0)),
        "SetPosition" => params
            .child_value(1)
            .get::<i64>()
            .map(|us| MediaKeyIntent::SeekToSeconds((us as f64) / 1_000_000.0)),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
struct LinuxMprisActive {
    connection: gio::DBusConnection,
    root_reg: Option<gio::RegistrationId>,
    player_reg: Option<gio::RegistrationId>,
    owner_id: Option<gio::OwnerId>,
    name_lost: Rc<Cell<bool>>,
    // Read-only D-Bus property cache; updated only by `publish`.
    reply_cache: Rc<RefCell<NowPlayingSnapshot>>,
}

#[cfg(target_os = "linux")]
impl Drop for LinuxMprisActive {
    fn drop(&mut self) {
        for id in [self.player_reg.take(), self.root_reg.take()]
            .into_iter()
            .flatten()
        {
            let _ = self.connection.unregister_object(id);
        }
        if let Some(owner) = self.owner_id.take() {
            gio::bus_unown_name(owner);
        }
    }
}

pub struct GlibMprisPort {
    #[cfg(target_os = "linux")]
    active: Option<LinuxMprisActive>,
}

impl fmt::Debug for GlibMprisPort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GlibMprisPort")
            .field("bus_available", &self.is_bus_available())
            .finish()
    }
}

impl GlibMprisPort {
    fn unavailable_because(reason: impl Into<String>) -> (Self, DesktopBusState) {
        (
            Self {
                #[cfg(target_os = "linux")]
                active: None,
            },
            DesktopBusState::Unavailable {
                reason: reason.into(),
            },
        )
    }

    /// Probes the session bus before connecting; returns an inert port if no bus is present or off Linux.
    #[must_use]
    pub fn connect(bus_name: &str, tx: Sender<Message>) -> (Self, DesktopBusState) {
        if !has_session_bus() {
            return Self::unavailable_because("no desktop session bus detected");
        }
        #[cfg(target_os = "linux")]
        {
            Self::connect_linux(bus_name, tx)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (bus_name, tx);
            Self::unavailable_because("MPRIS2 is only active on Linux")
        }
    }

    #[cfg(target_os = "linux")]
    fn connect_linux(bus_name: &str, tx: Sender<Message>) -> (Self, DesktopBusState) {
        let connection = match gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) {
            Ok(conn) => conn,
            Err(err) => return Self::unavailable_because(err.to_string()),
        };
        let node = match gio::DBusNodeInfo::for_xml(MPRIS_XML) {
            Ok(n) => n,
            Err(err) => return Self::unavailable_because(err.to_string()),
        };
        let (Some(root_iface), Some(player_iface)) = (
            node.lookup_interface(MPRIS_ROOT_IFACE),
            node.lookup_interface(MPRIS_PLAYER_IFACE),
        ) else {
            return Self::unavailable_because("MPRIS2 interface definition missing");
        };

        let reply_cache = Rc::new(RefCell::new(empty_snapshot()));
        let root_reg = match connection
            .register_object(MPRIS_OBJECT_PATH, &root_iface)
            .method_call(|_conn, _sender, _path, _iface, _method, _params, inv| {
                inv.return_value(None);
            })
            .property(|_conn, _sender, _path, _iface, prop| read_root_property(prop))
            .build()
        {
            Ok(id) => id,
            Err(err) => return Self::unavailable_because(err.to_string()),
        };

        let cache_for_props = Rc::clone(&reply_cache);
        let player_reg = match connection
            .register_object(MPRIS_OBJECT_PATH, &player_iface)
            .method_call(move |_conn, _sender, _path, _iface, method, params, inv| {
                if let Some(intent) = decode_player_method(method, &params) {
                    let _ = tx.try_send(Message::MediaKeyReceived(intent));
                }
                inv.return_value(None);
            })
            .property(move |_conn, _sender, _path, _iface, prop| {
                let snap = cache_for_props.borrow();
                read_player_property(&snap, prop)
            })
            .build()
        {
            Ok(id) => id,
            Err(err) => {
                let _ = connection.unregister_object(root_reg);
                return Self::unavailable_because(err.to_string());
            }
        };

        let name_lost = Rc::new(Cell::new(false));
        let lost_in_acquired = Rc::clone(&name_lost);
        let lost_in_cb = Rc::clone(&name_lost);
        let owner_id = gio::bus_own_name_on_connection(
            &connection,
            bus_name,
            gio::BusNameOwnerFlags::NONE,
            move |_, _| lost_in_acquired.set(false),
            move |_, _| lost_in_cb.set(true),
        );

        (
            Self {
                active: Some(LinuxMprisActive {
                    connection,
                    root_reg: Some(root_reg),
                    player_reg: Some(player_reg),
                    owner_id: Some(owner_id),
                    name_lost,
                    reply_cache,
                }),
            },
            DesktopBusState::Connected,
        )
    }
}

impl MediaControlsPort for GlibMprisPort {
    fn is_bus_available(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.active
                .as_ref()
                .is_some_and(|active| !active.name_lost.get() && !active.connection.is_closed())
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    fn publish(&mut self, snapshot: &NowPlayingSnapshot) {
        #[cfg(target_os = "linux")]
        {
            let mut signal_failed = false;
            if let Some(ref active) = self.active {
                if active.name_lost.get() || active.connection.is_closed() {
                    self.active = None;
                    return;
                }
                let signal_changed = {
                    let mut guard = active.reply_cache.borrow_mut();
                    let changed = guard.title != snapshot.title
                        || guard.playing != snapshot.playing
                        || guard.can_play != snapshot.can_play
                        || guard.can_pause != snapshot.can_pause
                        || guard.can_next != snapshot.can_next
                        || guard.can_previous != snapshot.can_previous
                        || guard.duration_secs.to_bits() != snapshot.duration_secs.to_bits();
                    *guard = snapshot.clone();
                    changed
                };
                if signal_changed {
                    let mut props = HashMap::new();
                    props.insert(
                        String::from("PlaybackStatus"),
                        playback_status_str(snapshot).to_variant(),
                    );
                    props.insert(String::from("Metadata"), build_metadata_variant(snapshot));
                    props.insert(String::from("CanPlay"), snapshot.can_play.to_variant());
                    props.insert(String::from("CanPause"), snapshot.can_pause.to_variant());
                    props.insert(String::from("CanGoNext"), snapshot.can_next.to_variant());
                    props.insert(
                        String::from("CanGoPrevious"),
                        snapshot.can_previous.to_variant(),
                    );
                    let invalidated: Vec<&str> = Vec::new();
                    let signal_body = (MPRIS_PLAYER_IFACE, props, invalidated).to_variant();
                    if active
                        .connection
                        .emit_signal(
                            None,
                            MPRIS_OBJECT_PATH,
                            DBUS_PROPERTIES_IFACE,
                            "PropertiesChanged",
                            Some(&signal_body),
                        )
                        .is_err()
                    {
                        signal_failed = true;
                    }
                }
            }
            if signal_failed {
                self.active = None;
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = snapshot;
        }
    }
}
