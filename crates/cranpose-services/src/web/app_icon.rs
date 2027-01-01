//! Lazy web favicon switcher (`<link rel="alternate icon" data-cranpose-icon="...">`).
//!
//! Keeps zero state in [`super::PageState`] so pages that never call
//! `app_icon` link zero bytes of this module.

use std::sync::Arc;

use js_sys::{Function, Reflect};
use wasm_bindgen::{JsCast, JsValue};

use crate::app_icon::{AppIconBackend, AppIconBackendRef, AppIconError, AppIconOutcome};

const ICON_ATTR: &str = "data-cranpose-icon";
const ACTIVE_ATTR: &str = "data-cranpose-active-icon";
const DEFAULT_HREF_ATTR: &str = "data-cranpose-default-icon";

pub(crate) fn backend() -> Option<AppIconBackendRef> {
    Some(Arc::new(WebAppIcon))
}

struct WebAppIcon;

impl AppIconBackend for WebAppIcon {
    fn supports_app_icon(&self) -> bool {
        !self.available_icons().is_empty()
    }

    fn active_icon(&self) -> Option<String> {
        primary_icon_link()?
            .get_attribute(ACTIVE_ATTR)
            .filter(|v| !v.is_empty())
    }

    fn available_icons(&self) -> Vec<String> {
        alternate_icon_links()
            .into_iter()
            .filter_map(|el| el.get_attribute(ICON_ATTR))
            .filter(|name| !name.is_empty())
            .collect()
    }

    fn set_icon(&self, icon: Option<&str>) -> Result<AppIconOutcome, AppIconError> {
        let links = alternate_icon_links();
        if links.is_empty() {
            return Err(AppIconError::Unsupported);
        }
        let primary = primary_icon_link().ok_or_else(|| {
            AppIconError::Failed("document has no primary favicon link element".into())
        })?;
        if primary.get_attribute(DEFAULT_HREF_ATTR).is_none()
            && let Some(href) = primary.get_attribute("href")
        {
            let _ = primary.set_attribute(DEFAULT_HREF_ATTR, &href);
        }
        match icon {
            None => {
                if let Some(default_href) = primary.get_attribute(DEFAULT_HREF_ATTR) {
                    let _ = primary.set_attribute("href", &default_href);
                }
                let _ = primary.remove_attribute(ACTIVE_ATTR);
                Ok(AppIconOutcome::Applied)
            }
            Some(name) => {
                let target = links
                    .into_iter()
                    .find(|el| el.get_attribute(ICON_ATTR).as_deref() == Some(name))
                    .ok_or_else(|| AppIconError::UnknownIcon(name.to_owned()))?;
                let href = target.get_attribute("href").ok_or_else(|| {
                    AppIconError::Failed(format!("alternate icon '{name}' is missing href"))
                })?;
                primary
                    .set_attribute("href", &href)
                    .map_err(|_| AppIconError::Failed("could not update favicon href".into()))?;
                let _ = primary.set_attribute(ACTIVE_ATTR, name);
                Ok(AppIconOutcome::Applied)
            }
        }
    }
}

fn document() -> Option<web_sys::Document> {
    web_sys::window().and_then(|window| window.document())
}

fn primary_icon_link() -> Option<web_sys::Element> {
    let doc = document()?;
    if let Ok(Some(el)) = doc.query_selector("link[rel='icon'], link[rel='shortcut icon']") {
        return Some(el);
    }
    let head = doc.query_selector("head").ok().flatten()?;
    let el = doc.create_element("link").ok()?;
    let _ = el.set_attribute("rel", "icon");
    let append = Reflect::get(head.as_ref(), &JsValue::from_str("appendChild"))
        .ok()
        .and_then(|v| v.dyn_into::<Function>().ok())?;
    let _ = append.call1(head.as_ref(), el.as_ref());
    Some(el)
}

fn alternate_icon_links() -> Vec<web_sys::Element> {
    let Some(doc) = document() else {
        return Vec::new();
    };
    let Ok(query_all) = Reflect::get(doc.as_ref(), &JsValue::from_str("querySelectorAll")) else {
        return Vec::new();
    };
    let Ok(func) = query_all.dyn_into::<Function>() else {
        return Vec::new();
    };
    let Ok(list) = func.call1(doc.as_ref(), &JsValue::from_str("link[data-cranpose-icon]")) else {
        return Vec::new();
    };
    let len = Reflect::get(&list, &JsValue::from_str("length"))
        .ok()
        .and_then(|v| v.as_f64())
        .map_or(0usize, |n| n.max(0.0) as usize);
    let mut out = Vec::with_capacity(len);
    for idx in 0..len {
        if let Ok(item) = Reflect::get_u32(&list, idx as u32)
            && let Ok(el) = item.dyn_into::<web_sys::Element>()
        {
            out.push(el);
        }
    }
    out
}
