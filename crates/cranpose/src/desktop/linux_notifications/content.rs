//! Freedesktop wire fields and the actions offered on one specific alert.
use cranpose_services::{
    NotificationInput, NotificationResponse, NotificationSound, Notifier, NotifyRequest,
    notification_categories, publish_notification_response, publish_opened_link,
};

use crate::dbus::{Body, Dict, Variant};

type Hints = Vec<(&'static str, Variant)>;

pub(super) struct Content {
    pub(super) body: Body,
    pub(super) routes: Routes,
}

#[derive(Default)]
pub(super) struct Routes {
    link: Option<String>,
    buttons: Vec<(String, String)>,
    reply: Option<String>,
}

impl Routes {
    pub(super) fn invoke(&self, id: &str, key: &str) -> bool {
        if key == "default"
            && let Some(link) = &self.link
        {
            publish_opened_link(link);
            return true;
        }
        let Some((_, action)) = self.buttons.iter().find(|(wire, _)| wire == key) else {
            return false;
        };
        respond(id, action, None);
        true
    }

    pub(super) fn reply(&self, id: &str, text: &str) -> bool {
        let Some(action) = &self.reply else {
            return false;
        };
        if text.trim().is_empty() {
            return false;
        }
        respond(id, action, Some(text.to_owned()));
        true
    }
}

fn respond(id: &str, action: &str, text: Option<String>) {
    publish_notification_response(NotificationResponse {
        notification_id: id.to_owned(),
        action_id: action.to_owned(),
        text,
    });
}

struct Fields {
    actions: Vec<String>,
    hints: Hints,
    routes: Routes,
}

impl Fields {
    fn new(request: &mut NotifyRequest, capabilities: &[String]) -> Self {
        let mut fields = Self {
            actions: Vec::new(),
            hints: Vec::new(),
            routes: Routes::default(),
        };
        let has = |name: &str| capabilities.iter().any(|item| item == name);
        if !has("actions") {
            return fields;
        }
        if let Some(link) = request.deeplink.take() {
            fields.actions.extend(["default".to_owned(), String::new()]);
            fields.routes.link = Some(link);
        }
        if let Some(id) = &request.category
            && let Some(groups) = notification_categories()
            && let Some(group) = groups.iter().find(|g| g.id == *id)
        {
            for button in &group.actions {
                let key = match &button.input {
                    NotificationInput::Button => {
                        // The wire key never contains application or account data.
                        let wire = format!("action-{}", fields.routes.buttons.len());
                        fields
                            .routes
                            .buttons
                            .push((wire.clone(), button.id.clone()));
                        wire
                    }
                    NotificationInput::Text { send, placeholder }
                        if has("inline-reply") && fields.routes.reply.is_none() =>
                    {
                        fields.routes.reply = Some(button.id.clone());
                        fields.hints.push((
                            "x-kde-reply-placeholder-text",
                            Variant::new(placeholder.clone()),
                        ));
                        fields
                            .hints
                            .push(("x-kde-reply-submit-button-text", Variant::new(send.clone())));
                        "inline-reply".to_owned()
                    }
                    NotificationInput::Text { .. } => continue,
                };
                fields.actions.extend([key, button.title.clone()]);
            }
        }
        fields
    }

    fn sound(&mut self, sound: NotificationSound, fallback: &dyn Notifier) {
        let hint = match sound {
            NotificationSound::Silent => ("suppress-sound", Variant::new(true)),
            NotificationSound::Named(name) if !name.is_empty() => {
                ("sound-name", Variant::new(name))
            }
            NotificationSound::Installed(clip) => {
                let Some(dir) = fallback.sound_directory() else {
                    return;
                };
                let path = dir.join(clip.file_name());
                let Some(path) = path.to_str() else {
                    return;
                };
                ("sound-file", Variant::new(path.to_owned()))
            }
            _ => return,
        };
        self.hints.push(hint);
    }
}

pub(super) fn content(
    mut request: NotifyRequest,
    replaces: u32,
    capabilities: &[String],
    fallback: &dyn Notifier,
) -> Content {
    let mut fields = Fields::new(&mut request, capabilities);
    fields.sound(request.sound, fallback);
    let app = cranpose_services::application_id().unwrap_or_else(|| "cranpose".to_owned());
    fields
        .hints
        .push(("desktop-entry", Variant::new(app.clone())));
    let body = if capabilities.iter().any(|name| name == "body-markup") {
        request
            .body
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    } else {
        request.body
    };
    // The notification server chooses the default duration. Progress stays until cancelled.
    let expiry = if request.ongoing { 0_i32 } else { -1 };
    Content {
        body: Body::of(&(
            app,
            replaces,
            "",
            request.title,
            body,
            fields.actions,
            Dict(fields.hints),
            expiry,
        )),
        routes: fields.routes,
    }
}
