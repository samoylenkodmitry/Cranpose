use std::fmt::Write;

use cranpose_services::{
    NotificationAction, NotificationInput, NotificationResponse, NotificationSound, NotifyRequest,
    notification_categories, publish_notification_response, publish_opened_link,
};
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::IPropertyValue,
    UI::Notifications::ToastActivatedEventArgs,
    core::{HSTRING, Interface, Result},
};

const INPUT: &str = "reply";
const MAX_ACTIONS: usize = 5;

pub(super) struct Actions {
    notification: String,
    link: Option<String>,
    category: Option<String>,
    items: Vec<NotificationAction>,
}

impl Actions {
    pub(super) fn new(request: &NotifyRequest) -> Self {
        let groups = notification_categories();
        let group = groups.as_deref().and_then(|groups| {
            groups
                .iter()
                .find(|group| Some(&group.id) == request.category.as_ref())
        });
        let mut editor = false;
        let items = group
            .into_iter()
            .flat_map(|group| &group.actions)
            .filter(|action| match action.input {
                NotificationInput::Button => true,
                NotificationInput::Text { .. } => !std::mem::replace(&mut editor, true),
            })
            .take(MAX_ACTIONS)
            .cloned()
            .collect();
        Self {
            notification: request.id.clone(),
            link: request.deeplink.clone(),
            category: request.category.clone(),
            items,
        }
    }

    pub(super) fn activate(&self, event: &ToastActivatedEventArgs) -> Result<()> {
        let argument = event.Arguments()?.to_string();
        if argument.is_empty() {
            if let Some(link) = &self.link {
                publish_opened_link(link.clone());
            }
            return Ok(());
        }
        let Some(action) = self.items.iter().find(|item| item.id == argument) else {
            return Ok(());
        };
        // A change to the active category can remove a button while an alert is visible.
        if !notification_categories().is_some_and(|groups| {
            groups.iter().any(|group| {
                Some(&group.id) == self.category.as_ref() && group.actions.contains(action)
            })
        }) {
            return Ok(());
        }
        let text = match action.input {
            NotificationInput::Button => None,
            NotificationInput::Text { .. } => {
                let value = event
                    .UserInput()?
                    .Lookup(&HSTRING::from(INPUT))?
                    .cast::<IPropertyValue>()?
                    .GetString()?
                    .to_string();
                if value.trim().is_empty() {
                    return Ok(());
                }
                Some(value)
            }
        };
        publish_notification_response(NotificationResponse {
            notification_id: self.notification.clone(),
            action_id: action.id.clone(),
            text,
        });
        Ok(())
    }

    pub(super) fn document(
        &self,
        request: &NotifyRequest,
        sounds: Option<&std::path::Path>,
    ) -> Result<XmlDocument> {
        let mut xml = format!(
            r#"<toast><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual>"#,
            escape(&request.title),
            escape(&request.body)
        );
        if !self.items.is_empty() {
            xml.push_str("<actions>");
            for item in &self.items {
                if let NotificationInput::Text { placeholder, .. } = &item.input {
                    write!(
                        xml,
                        r#"<input id="{INPUT}" type="text" placeHolderContent="{}"/>"#,
                        escape(placeholder)
                    )
                    .expect("write to String");
                }
            }
            for item in &self.items {
                let id = escape(&item.id);
                match &item.input {
                    NotificationInput::Button => write!(
                        xml,
                        r#"<action content="{}" arguments="{id}"/>"#,
                        escape(&item.title)
                    ),
                    NotificationInput::Text { send, .. } => write!(
                        xml,
                        r#"<action content="{}" arguments="{id}" hint-inputId="{INPUT}"/>"#,
                        escape(send)
                    ),
                }
                .expect("write to String");
            }
            xml.push_str("</actions>");
        }
        match &request.sound {
            NotificationSound::Silent => xml.push_str(r#"<audio silent="true"/>"#),
            NotificationSound::Installed(clip) if sounds.is_some() => {
                write!(
                    xml,
                    r#"<audio src="ms-appdata:///local/{}"/>"#,
                    clip.file_name()
                )
                .expect("write to String");
            }
            NotificationSound::Named(name)
                if !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) =>
            {
                write!(xml, r#"<audio src="ms-appx:///{name}"/>"#).expect("write to String");
            }
            _ => {}
        }
        xml.push_str("</toast>");
        let document = XmlDocument::new()?;
        document.LoadXml(&HSTRING::from(xml.as_str()))?;
        Ok(document)
    }
}

fn escape(text: &str) -> String {
    let mut value = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => value.push_str("&amp;"),
            '<' => value.push_str("&lt;"),
            '>' => value.push_str("&gt;"),
            '"' => value.push_str("&quot;"),
            '\'' => value.push_str("&apos;"),
            '\t' | '\r' | '\n' => value.push(ch),
            '\u{0}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => {}
            _ => value.push(ch),
        }
    }
    value
}
