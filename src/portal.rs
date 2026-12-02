// SPDX-License-Identifier: GPL-3.0-or-later
use anyhow::{Result, ensure};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};
use xr_component_ipc::AetherColorScheme;
use zbus::{
    Connection,
    fdo::{Error, RequestNameFlags, RequestNameReply},
    object_server::SignalEmitter,
    zvariant::OwnedValue,
};

const BUS_NAME: &str = "org.freedesktop.impl.portal.desktop.xros";
const PATH: &str = "/org/freedesktop/portal/desktop";
const APPEARANCE: &str = "org.freedesktop.appearance";
const COLOR_SCHEME: &str = "color-scheme";

type SettingsMap = BTreeMap<String, BTreeMap<String, OwnedValue>>;

#[derive(Clone, Default)]
struct Settings(Arc<AtomicU32>);

#[zbus::interface(name = "org.freedesktop.impl.portal.Settings")]
impl Settings {
    #[zbus(property)]
    fn version(&self) -> u32 {
        1
    }

    fn read(&self, namespace: &str, key: &str) -> zbus::fdo::Result<OwnedValue> {
        if (namespace, key) != (APPEARANCE, COLOR_SCHEME) {
            return Err(Error::InvalidArgs("Unknown desktop setting".into()));
        }
        Ok(self.0.load(Ordering::Relaxed).into())
    }

    fn read_all(&self, namespaces: Vec<String>) -> SettingsMap {
        let matches = namespaces.is_empty()
            || namespaces.iter().any(|pattern| {
                pattern.is_empty()
                    || pattern == APPEARANCE
                    || pattern
                        .strip_suffix('*')
                        .is_some_and(|prefix| APPEARANCE.starts_with(prefix))
            });
        if !matches {
            return BTreeMap::new();
        }
        BTreeMap::from([(
            APPEARANCE.into(),
            BTreeMap::from([(COLOR_SCHEME.into(), self.0.load(Ordering::Relaxed).into())]),
        )])
    }

    #[zbus(signal)]
    async fn setting_changed(
        emitter: &SignalEmitter<'_>,
        namespace: &str,
        key: &str,
        value: OwnedValue,
    ) -> zbus::Result<()>;
}

pub struct AppearancePortal<'a> {
    connection: &'a Connection,
    settings: Settings,
}

impl<'a> AppearancePortal<'a> {
    /// Uses the verified private XR session connection.
    pub async fn export(connection: &'a Connection) -> Result<Self> {
        let settings = Settings::default();
        connection
            .object_server()
            .at(PATH, settings.clone())
            .await?;
        let reply = connection
            .request_name_with_flags(BUS_NAME, RequestNameFlags::DoNotQueue.into())
            .await?;
        ensure!(
            reply == RequestNameReply::PrimaryOwner,
            "XR settings portal name is already owned"
        );
        Ok(Self {
            connection,
            settings,
        })
    }

    pub async fn set_scheme(&self, scheme: Option<AetherColorScheme>) -> Result<()> {
        // XDG Desktop Portal describes an unspecified appearance as preference 0.
        let value = match scheme {
            Some(AetherColorScheme::Dark) => 1u32,
            Some(AetherColorScheme::Light) => 2u32,
            None => 0u32,
        };
        if self.settings.0.swap(value, Ordering::Relaxed) != value {
            let emitter = SignalEmitter::new(self.connection, PATH)?;
            Settings::setting_changed(&emitter, APPEARANCE, COLOR_SCHEME, value.into()).await?;
            // GTK 3 Wayland clients read the desktop GTK theme. Serialize
            // writes with portal transitions and let dconf notify live apps.
            if let Some(scheme) = scheme {
                let name = match scheme {
                    AetherColorScheme::Dark => "XROS-Adwaita-dark",
                    AetherColorScheme::Light => "Adwaita",
                };
                let status = tokio::process::Command::new("gsettings")
                    .args(["set", "org.gnome.desktop.interface", "gtk-theme", name])
                    .status().await;
                if !matches!(status, Ok(s) if s.success()) {
                    eprintln!("GTK desktop appearance update failed");
                }
            }
        }
        Ok(())
    }
}
