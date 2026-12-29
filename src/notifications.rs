use crate::engine::Result;
use windows::{
    core::HSTRING,
    Data::Xml::Dom::XmlDocument,
    Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_SINGLETHREADED},
    UI::Notifications::{ToastNotification, ToastNotificationManager},
};

const APP_ID: &str = "Daniell2019UKR.Portico";
const APP_KEY: &str = r"Software\Classes\AppUserModelId\Daniell2019UKR.Portico";

pub struct ReleaseNotice {
    pub name: String,
    pub version: String,
}

pub fn show(found: &[ReleaseNotice], installed: &[ReleaseNotice]) -> Result<()> {
    let (title, body) = match (found.is_empty(), installed.is_empty()) {
        (true, true) => return Ok(()),
        (false, true) => ("Доступны обновления", releases_line(found)),
        (true, false) => ("Обновления установлены", releases_line(installed)),
        (false, false) => (
            "Обновления программ",
            format!(
                "Установлено: {}\nДоступно: {}",
                releases_line(installed),
                releases_line(found)
            ),
        ),
    };

    let _apartment = Apartment::enter()?;
    windows_registry::CURRENT_USER
        .create(APP_KEY)?
        .set_string("DisplayName", "Portico")?;
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(toast_xml(title, &body)))?;
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?.Show(&toast)?;
    Ok(())
}

pub fn unregister() {
    let _ = windows_registry::CURRENT_USER.remove_tree(APP_KEY);
}

struct Apartment(bool);

impl Apartment {
    fn enter() -> Result<Self> {
        // Each successful initialization needs its matching uninitialization on this thread.
        match unsafe { RoInitialize(RO_INIT_SINGLETHREADED) } {
            Ok(()) => Ok(Self(true)),
            Err(error) if error.code().0 as u32 == 0x80010106 => Ok(Self(false)),
            Err(error) => Err(error.into()),
        }
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { RoUninitialize() };
        }
    }
}

fn releases_line(releases: &[ReleaseNotice]) -> String {
    let entries: Vec<_> = releases
        .iter()
        .take(2)
        .map(|release| {
            let name: String = release.name.chars().take(48).collect();
            let version: String = release.version.chars().take(24).collect();
            format!("{name} {version}")
        })
        .collect();
    let mut line = entries.join(", ");
    if releases.len() > 2 {
        line.push_str(&format!(" и ещё {}", releases.len() - 2));
    }
    line
}

fn toast_xml(title: &str, body: &str) -> String {
    let escape = |value: &str| {
        value
            .chars()
            .filter(|c| !c.is_control() || *c == '\n')
            .collect::<String>()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    format!(
        r#"<toast><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual><audio silent="true"/></toast>"#,
        escape(title),
        escape(body)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_text_is_escaped_and_grouped() {
        let release = || ReleaseNotice {
            name: "a&b <tools>".into(),
            version: "v4".into(),
        };
        let line = releases_line(&[release(), release(), release()]);
        assert_eq!(line, "a&b <tools> v4, a&b <tools> v4 и ещё 1");
        let xml = toast_xml("Обновления программ", &line);
        assert!(xml.contains("a&amp;b &lt;tools&gt; v4"));
        assert!(xml.contains(r#"<audio silent="true"/>"#));
    }
}
