//! macOS 通用剪贴板的整份快照与还原。
//!
//! `arboard` 只认识纯文本：听写上屏前如果剪贴板里是图片、富文本或 Finder 文件，
//! 覆盖之后原来的内容就永久丢了。这一层直接走 `NSPasteboard`，逐个 item、逐个类型
//! 取原始字节，覆盖后原样写回；写听写文本时给第一个 item 打上
//! `org.nspasteboard.TransientType`（nspasteboard.org 约定），剪贴板管理器不会把
//! 听写文本记进历史。

use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSData, NSString};

/// nspasteboard.org 的瞬时标记：剪贴板管理器据此跳过这条记录。
const TRANSIENT_TYPE: &str = "org.nspasteboard.TransientType";
/// `NSPasteboardTypeString` 的原始值。
const PLAIN_TEXT_TYPE: &str = "public.utf8-plain-text";
/// 旧式纯文本类型，个别老应用只发这个。
const LEGACY_TEXT_TYPE: &str = "NSStringPboardType";
/// 快照字节上限：超出上限的类型不再取，快照记为不完整。
pub const MAX_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;

/// 剪贴板上的一种类型及其原始字节。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardFormat {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// 覆盖前剪贴板的全部内容。
#[derive(Debug, Clone, Default)]
pub struct PasteboardSnapshot {
    /// 每个 item 的类型列表，顺序就是粘贴顺序。
    pub items: Vec<Vec<ClipboardFormat>>,
    /// false 表示至少有一种类型没取到（延迟渲染失败或超出上限），还原后内容会缺。
    pub complete: bool,
}

impl PasteboardSnapshot {
    /// 当时剪贴板是空的（没有携带任何可读类型）。
    pub fn is_empty(&self) -> bool {
        self.items.iter().all(Vec::is_empty)
    }

    /// 第一份纯文本；图片、富文本的字节不进日志，也不在这里返回。
    pub fn text(&self) -> Option<String> {
        self.items
            .iter()
            .flatten()
            .find(|format| format.name == PLAIN_TEXT_TYPE || format.name == LEGACY_TEXT_TYPE)
            .and_then(|format| String::from_utf8(format.bytes.clone()).ok())
    }
}

/// 取当前通用剪贴板的整份快照。取不到的类型被跳过并记 `complete = false`。
pub fn snapshot() -> PasteboardSnapshot {
    autoreleasepool(|_| {
        let pasteboard = unsafe { NSPasteboard::generalPasteboard() };
        let Some(items) = (unsafe { pasteboard.pasteboardItems() }) else {
            return PasteboardSnapshot::default();
        };
        let mut kept: Vec<Vec<ClipboardFormat>> = Vec::new();
        let mut complete = true;
        let mut total = 0usize;
        for item in items.iter() {
            let kinds = unsafe { item.types() };
            let mut formats = Vec::new();
            for kind in kinds.iter() {
                // 向宿主应用索取延迟渲染的数据，可能要等它一会儿。
                match unsafe { item.dataForType(kind) } {
                    Some(data) if total + data.len() <= MAX_SNAPSHOT_BYTES => {
                        total += data.len();
                        formats.push(ClipboardFormat {
                            name: kind.to_string(),
                            bytes: data.bytes().to_vec(),
                        });
                    }
                    Some(data) => {
                        log::warn!(
                            "[insertion] pasteboard snapshot hit the {} byte cap; {} ({} bytes) is dropped",
                            MAX_SNAPSHOT_BYTES,
                            kind,
                            data.len()
                        );
                        complete = false;
                    }
                    None => {
                        log::warn!(
                            "[insertion] pasteboard type {} could not be read; the snapshot is partial",
                            kind
                        );
                        complete = false;
                    }
                }
            }
            if !formats.is_empty() {
                kept.push(formats);
            }
        }
        PasteboardSnapshot { items: kept, complete }
    })
}

/// 清空剪贴板并写入一段听写文本，首个 item 标记为瞬时；返回写后的 `changeCount`。
pub fn write_transient_text(text: &str) -> Result<i64, String> {
    autoreleasepool(|_| {
        let pasteboard = unsafe { NSPasteboard::generalPasteboard() };
        unsafe { pasteboard.clearContents() };
        let item = unsafe { NSPasteboardItem::new() };
        let plain = NSString::from_str(PLAIN_TEXT_TYPE);
        let payload = NSData::with_bytes(text.as_bytes());
        if !unsafe { item.setData_forType(&payload, &plain) } {
            return Err("the pasteboard refused the plain-text write".to_string());
        }
        let transient = NSString::from_str(TRANSIENT_TYPE);
        unsafe { item.setData_forType(&NSData::with_bytes(&[]), &transient) };
        let object: Retained<ProtocolObject<dyn NSPasteboardWriting>> =
            ProtocolObject::from_retained(item);
        let objects = NSArray::from_vec(vec![object]);
        if unsafe { pasteboard.writeObjects(&objects) } {
            Ok(unsafe { pasteboard.changeCount() } as i64)
        } else {
            Err("the pasteboard refused the transient write".to_string())
        }
    })
}

/// 把快照原样写回通用剪贴板；空快照表示当时剪贴板是空的，清空即可。
pub fn restore(snapshot: &PasteboardSnapshot) -> Result<(), String> {
    autoreleasepool(|_| {
        let pasteboard = unsafe { NSPasteboard::generalPasteboard() };
        unsafe { pasteboard.clearContents() };
        if snapshot.is_empty() {
            return Ok(());
        }
        let objects: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = snapshot
            .items
            .iter()
            .map(|formats| {
                let item = unsafe { NSPasteboardItem::new() };
                for format in formats {
                    let payload = NSData::with_bytes(&format.bytes);
                    let kind = NSString::from_str(&format.name);
                    if !unsafe { item.setData_forType(&payload, &kind) } {
                        log::warn!(
                            "[insertion] the pasteboard refused to take {} back ({} bytes)",
                            format.name,
                            format.bytes.len()
                        );
                    }
                }
                ProtocolObject::from_retained(item)
            })
            .collect();
        let array = NSArray::from_vec(objects);
        if unsafe { pasteboard.writeObjects(&array) } {
            Ok(())
        } else {
            Err("the pasteboard refused the restore".to_string())
        }
    })
}

/// 当前 `changeCount`；任何写入（包括我们自己的）都会让它前进。
pub fn change_count() -> Option<i64> {
    autoreleasepool(|_| {
        let pasteboard = unsafe { NSPasteboard::generalPasteboard() };
        Some(unsafe { pasteboard.changeCount() } as i64)
    })
}

/// 剪贴板里当前的纯文本，还原守卫用。
pub fn current_text() -> Option<String> {
    autoreleasepool(|_| {
        let pasteboard = unsafe { NSPasteboard::generalPasteboard() };
        let kind = NSString::from_str(PLAIN_TEXT_TYPE);
        let data = unsafe { pasteboard.dataForType(&kind) }?;
        String::from_utf8(data.bytes().to_vec()).ok()
    })
}
