//! Backend d'entrées via `device_query` (X11, Windows, macOS).

use std::io;
use std::sync::mpsc::Sender;
use std::sync::OnceLock;
use std::time::Duration;

use device_query::{DeviceEvents, DeviceEventsHandler, DeviceQuery, DeviceState, MouseButton};

use super::{Button, InputBackend, InputEvent, InputHandle};

/// Capture via la boucle d'événements de `device_query`.
pub struct DeviceQueryBackend;

/// Récupère ou initialise l'instance partagée de [`DeviceEventsHandler`].
///
/// `device_query` n'autorise qu'une seule boucle d'événements par processus
/// (`EVENT_LOOP` statique). Partager le gestionnaire permet de s'abonner et
/// se désabonner proprement au fil des enregistrements successifs.
fn shared_handler() -> Option<&'static DeviceEventsHandler> {
    static HANDLER: OnceLock<Option<DeviceEventsHandler>> = OnceLock::new();
    HANDLER
        .get_or_init(|| DeviceEventsHandler::new(Duration::from_millis(10)))
        .as_ref()
}

#[cfg(target_os = "macos")]
fn check_accessibility() -> io::Result<()> {
    extern "C" {
        fn AXIsProcessTrusted() -> bool;
    }
    if unsafe { !AXIsProcessTrusted() } {
        return Err(io::Error::other(
            "permissions d'accessibilité manquantes (Réglages Système > Confidentialité et sécurité > Accessibilité)",
        ));
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn check_accessibility() -> io::Result<()> {
    Ok(())
}

impl InputBackend for DeviceQueryBackend {
    fn name(&self) -> &'static str {
        "device_query (X11/Windows/macOS)"
    }

    fn start(&self, tx: Sender<InputEvent>) -> io::Result<InputHandle> {
        check_accessibility()?;

        let handler =
            shared_handler().ok_or_else(|| io::Error::other("boucle d'événements indisponible"))?;

        // Chaque garde maintient son callback abonné ; on les conserve toutes.
        let mut guards: Vec<Box<dyn std::any::Any + Send + Sync>> = Vec::new();

        let t = tx.clone();
        guards.push(Box::new(handler.on_mouse_up(move |button| {
            let pos = Some(DeviceState::new().get_mouse().coords);
            let _ = t.send(InputEvent::MouseUp {
                button: from_dq_button(*button),
                pos,
            });
        })));

        let t = tx.clone();
        guards.push(Box::new(handler.on_key_down(move |key| {
            let _ = t.send(InputEvent::KeyDown(*key));
        })));

        let t = tx;
        guards.push(Box::new(handler.on_key_up(move |key| {
            let _ = t.send(InputEvent::KeyUp(*key));
        })));

        Ok(InputHandle::new(guards))
    }
}

fn from_dq_button(b: MouseButton) -> Button {
    match b {
        1 => Button::Left,
        2 => Button::Middle,
        3 => Button::Right,
        other => Button::Other(other as u16),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_shared_handler_idempotent() {
        let h1 = shared_handler();
        let h2 = shared_handler();
        assert!(h1.is_some());
        assert!(h2.is_some());
        assert_eq!(
            h1.map(|p| p as *const _),
            h2.map(|p| p as *const _),
            "shared_handler should return the exact same static reference"
        );
    }

    #[test]
    fn test_multiple_sequential_sessions() {
        let Some(handler) = shared_handler() else {
            return;
        };

        // Session 1
        let (tx1, rx1) = std::sync::mpsc::channel();
        let g1 = handler.on_key_down(move |k| {
            let _ = tx1.send(*k);
        });
        drop(g1);
        drop(rx1);

        // Session 2
        let (tx2, rx2) = std::sync::mpsc::channel();
        let g2 = handler.on_key_down(move |k| {
            let _ = tx2.send(*k);
        });
        drop(g2);
        drop(rx2);
    }
}
