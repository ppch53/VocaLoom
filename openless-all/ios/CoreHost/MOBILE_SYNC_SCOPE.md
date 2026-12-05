# Core v1 scope for iOS

iOS applies explicit user changes to a previously observed version of the remote document set. The reviewed remote revision is required before first enable on an existing vault. Failed or stale writes leave the last remote version intact.

| iOS scope | Core v1 type | Fields |
| --- | --- | --- |
| `confirmedVocabulary` | `dictionary`, one logical document per stable Core dictionary ID | Explicitly confirmed local entries can change `phrase`, `note` and `enabled`. Additions carry their generated ID and creation time. An existing `createdAt`, `hits` and `sortIndex` is preserved. |
| `modeStyleReferences` | `preferences`, one logical document per registered field | `defaultMode`, `enabledModes`, `activeStylePackId` and `selectionPolishStylePackId` after explicit edits. |

An omitted field or dictionary entry makes no change. An explicit deletion yields a tombstone at the observed revision for its authorized ID. When the same row changed remotely since that revision, the user must review it. A missing local style resolves to raw dictation at runtime. The remote style ID stays in the Core document and remains available to clients that have that pack.

When iOS publishes a new reference to a built-in style, Core v1 requires a matching `style_packs` document. iOS adds the definition shipped with the app when the vault lacks the document. An existing remote document takes precedence, and a tombstone blocks the addition. The iOS edit scope still covers the reference fields in the table.

The round-trip fixtures retain all unrelated documents and tombstones, including history, providers, credentials, other-device profiles, and unknown portable fields. They use the unchanged Core v1 validator. The runtime sync gate requires separate endpoint and cross-device testing before production writes.
