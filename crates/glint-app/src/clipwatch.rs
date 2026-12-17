//! Reading what was copied off the pasteboard (for clipboard history) and
//! putting a history entry back on it.

use std::hash::{Hash, Hasher};
use std::path::Path;

use glint_core::clipboard::{Clip, ClipKind};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSPasteboard, NSPasteboardTypePNG, NSPasteboardTypeString, NSPasteboardTypeTIFF, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSData, NSDictionary, NSString, NSURL};

const FILE_URL: &str = "public.file-url";

/// The pasteboard's type identifiers (to spot password-manager copies).
pub fn types(pb: &NSPasteboard) -> Vec<String> {
    pb.types().map(|t| t.iter().map(|s| s.to_string()).collect()).unwrap_or_default()
}

/// What's on the pasteboard, as a history entry: files, else text, else an
/// image (saved as PNG under `image_dir`, named by content so the same
/// image is stored once).
pub fn read(pb: &NSPasteboard, image_dir: Option<&Path>) -> Option<(ClipKind, String)> {
    let types = types(pb);
    if types.iter().any(|t| t == FILE_URL) {
        let paths: Vec<String> = pb
            .pasteboardItems()
            .map(|items| items.to_vec())
            .unwrap_or_default()
            .iter()
            .filter_map(|item| item.stringForType(&NSString::from_str(FILE_URL)))
            .filter_map(|s| NSURL::URLWithString(&s))
            .filter_map(|u| u.path())
            .map(|p| p.to_string())
            .collect();
        if !paths.is_empty() {
            return Some((ClipKind::Files, paths.join("\n")));
        }
    }
    if let Some(s) = pb.stringForType(unsafe { NSPasteboardTypeString }) {
        let s = s.to_string();
        if !s.trim().is_empty() {
            return Some((ClipKind::Text, s));
        }
    }
    let dir = image_dir?;
    let png = match pb.dataForType(unsafe { NSPasteboardTypePNG }) {
        Some(d) => d,
        None => {
            let tiff = pb.dataForType(unsafe { NSPasteboardTypeTIFF })?;
            let rep = NSBitmapImageRep::imageRepWithData(&tiff)?;
            unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }?
        }
    };
    let bytes = png.to_vec();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    let _ = std::fs::create_dir_all(dir);
    let path = dir.join(format!("{:016x}.png", h.finish()));
    if !path.exists() {
        std::fs::write(&path, &bytes).ok()?;
    }
    Some((ClipKind::Image, path.to_string_lossy().into_owned()))
}

/// Put `clip` on the pasteboard.
pub fn write(pb: &NSPasteboard, clip: &Clip) {
    pb.clearContents();
    match clip.kind {
        ClipKind::Text => {
            pb.setString_forType(&NSString::from_str(&clip.text), unsafe { NSPasteboardTypeString });
        }
        ClipKind::Files => {
            let urls: Vec<Retained<NSURL>> = clip.text.lines().map(|p| NSURL::fileURLWithPath(&NSString::from_str(p))).collect();
            let objs: Vec<&ProtocolObject<dyn NSPasteboardWriting>> = urls.iter().map(|u| ProtocolObject::from_ref(&**u)).collect();
            pb.writeObjects(&NSArray::from_slice(&objs));
        }
        ClipKind::Image => {
            if let Ok(bytes) = std::fs::read(&clip.text) {
                pb.setData_forType(Some(&NSData::with_bytes(&bytes)), unsafe { NSPasteboardTypePNG });
            }
        }
    }
}
