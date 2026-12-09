//! The route frames took to each monitor at its last full-screen start, as
//! the game's process writes it in the cache folder for the launch screen
//! to read: straight out of the card to the display, or composed by the
//! desktop first, with the card that drew and what decided it. A start in
//! a window says nothing of a monitor's route and writes none. A monitor
//! is named by [`key`], never by its serial number or its connector.

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::monitor::MonitorId;

/// The file's name in the cache folder.
pub const FILE: &str = "routes.toml";

/// How the routes file names the monitor `id`: its name and its maker and
/// model, and a short hash of its identity, so each monitor keeps a name
/// of its own while the file holds no serial number or connector. The PC's
/// own panel is hashed without its connector, which a laptop's MUX changes as
/// it moves the panel between cards, so the panel keeps one name read on
/// either card.
pub fn key(id: &MonitorId) -> String {
    let mut lasting = id.clone();
    if lasting.built_in {
        lasting.connector.clear();
    }
    let mut hash: u32 = 0x811C_9DC5;
    for byte in lasting.to_string().bytes() {
        hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    }
    let named = match (id.name.is_empty(), id.product.is_empty()) {
        (false, false) => format!("{} ({})", id.name, id.product),
        (false, true) => id.name.clone(),
        (true, false) => id.product.clone(),
        (true, true) => String::from("display"),
    };
    format!("{named} #{hash:08x}")
}

/// The route frames took to one monitor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    /// The monitor, as [`key`] names it.
    pub monitor: String,
    /// The card that drew the frames.
    pub card: String,
    /// Whether frames went straight out of the swap chain to the display.
    pub direct: bool,
    /// Whether the display hangs off the card that drew.
    pub same_card: bool,
    /// Whether the game's window covered the display exactly.
    pub fills: bool,
}

/// The routes of every monitor a full-screen start has shown on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Routes {
    /// Each monitor's, one each.
    #[serde(default, rename = "route")]
    pub routes: Vec<Route>,
}

impl Routes {
    /// The routes `text` holds; none for text that holds no routes.
    pub fn parse(text: &str) -> Self {
        toml::from_str(text).unwrap_or_default()
    }

    /// The routes as the file holds them.
    pub fn text(&self) -> String {
        toml::to_string(self).unwrap_or_default()
    }

    /// The route frames took to the monitor [`key`] names `monitor`, if any.
    pub fn of(&self, monitor: &str) -> Option<&Route> {
        self.routes.iter().find(|route| route.monitor == monitor)
    }

    /// With `route` in place of any its monitor had.
    #[must_use]
    pub fn with(mut self, route: Route) -> Self {
        self.routes.retain(|kept| kept.monitor != route.monitor);
        self.routes.push(route);
        self
    }

    /// The routes the file at `path` holds; none when it cannot be read.
    pub fn read(path: &Path) -> Self {
        std::fs::read_to_string(path).map_or_else(|_| Self::default(), |text| Self::parse(&text))
    }

    /// Writes the routes whole to the file at `path`, by way of a file
    /// beside it, so a reader never finds half of them.
    ///
    /// # Errors
    ///
    /// The file system's.
    pub fn write(&self, path: &Path) -> io::Result<()> {
        let part = path.with_extension("part");
        std::fs::write(&part, self.text())?;
        std::fs::rename(part, path)
    }
}

#[cfg(test)]
mod tests {
    use super::{Route, Routes, key};
    use crate::monitor::MonitorId;

    /// A made-up monitor's route.
    fn route(monitor: &str, direct: bool) -> Route {
        Route {
            monitor: monitor.to_owned(),
            card: String::from("Card A"),
            direct,
            same_card: direct,
            fills: true,
        }
    }

    /// Routes read back from their text and from their file, a monitor's
    /// new route takes the place of its old one, and text or a file that
    /// holds no routes reads as none.
    #[test]
    fn routes_read_back_as_written() {
        let routes = Routes::default()
            .with(route("Studio 27 (ABC1234#A1B2C3D4)", true))
            .with(route("Panel (XYZ0001, built-in)", false))
            .with(route("Studio 27 (ABC1234#A1B2C3D4)", false));
        assert_eq!(routes.routes.len(), 2);
        assert_eq!(
            routes
                .of("Studio 27 (ABC1234#A1B2C3D4)")
                .map(|kept| kept.direct),
            Some(false)
        );
        assert_eq!(Routes::parse(&routes.text()), routes);
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(super::FILE);
        routes.write(&path).unwrap();
        assert_eq!(Routes::read(&path), routes);
        assert!(!path.with_extension("part").exists());
        assert_eq!(Routes::parse("not = [routes"), Routes::default());
        assert_eq!(
            Routes::read(&folder.path().join("none.toml")),
            Routes::default()
        );
    }

    /// A monitor's key names it by its name and model with a hash, never
    /// its serial number or connector; twins told apart by those alone
    /// keep keys of their own, one monitor always gets the same key, and
    /// the PC's own panel keeps its key when the MUX gives it another
    /// connector.
    #[test]
    fn keys_name_monitors_without_their_serials() {
        let one = MonitorId::new("Studio 27", "ABC1234", "A1B2C3D4", None, "", false);
        let twin = MonitorId::new("Studio 27", "ABC1234", "E5F6A7B8", None, "", false);
        let plugged = MonitorId::new("Studio 27", "ABC1234", "", None, "5&20b&0&UID7", false);
        let said = key(&one);
        assert!(said.starts_with("Studio 27 (ABC1234) #"), "{said}");
        assert_eq!(said.len(), "Studio 27 (ABC1234) #".len() + 8);
        assert!(!said.contains("A1B2C3D4"));
        assert!(!key(&plugged).contains("UID7"));
        assert_ne!(said, key(&twin));
        assert_ne!(said, key(&plugged));
        assert_eq!(said, key(&one.clone()));
        let other_connector =
            MonitorId::new("Studio 27", "ABC1234", "", None, "5&20b&0&UID8", false);
        assert_ne!(key(&plugged), key(&other_connector));
        let on_intel = MonitorId::new("Panel 16", "XYZ0F00", "", None, "4&10a&0&UID1", true);
        let on_rtx = MonitorId::new("Panel 16", "XYZ0F00", "", None, "4&20b&0&UID9", true);
        assert_eq!(key(&on_intel), key(&on_rtx));
        assert!(!key(&on_intel).contains("UID"));
    }
}
