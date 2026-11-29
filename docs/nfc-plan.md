# NFC tag reading scope and implementation plan

T546 research supports a read-only tag-to-computer feature using Android reader
mode and the existing authenticated attachment. NFC sharing is unimplemented
and paused pending explicit owner resumption. This page describes a proposed
first version using standard NDEF records. The supported tag technologies and
delivery interfaces still need a contract.

```mermaid
flowchart LR
    Tag[NFC tag] --> Reader[Proposed foreground Android reader]
    Reader --> Bounds[Validate bounded NDEF records]
    Bounds --> Link[Authenticated connection]
    Link --> List[Read-only computer list or JSON]
    List --> Save[User chooses Copy or Save]
```

NDEF is a standard format for tag records. The proposed reader would deliver
records; it would not open links or run their contents.

## Verified platform capabilities

On September 30, read-only queries against the connected RugKing Pad 2 Pro,
Android API 36, returned `android.hardware.nfc`, `android.hardware.nfc.any`,
`android.hardware.nfc.hce` and `android.hardware.nfc.uicc`; `service check nfc`
reported the NFC service. This establishes advertised hardware/service presence,
not enabled reader state or successful tag reads. No NFC setting or tag was
changed; this was a capability query, not a tag-reading trial.

Android's reader mode is available from API 19 and is limited to a foreground
Activity. Reader mode temporarily changes NFC operation, including card-emulation
availability, so the adapter must disable it when sharing stops or the Activity
pauses. Capability reporting must distinguish absent hardware, disabled NFC and
an active session. [NfcAdapter reference](https://developer.android.com/reference/android/nfc/NfcAdapter#enableReaderMode(android.app.Activity,%20android.nfc.NfcAdapter.ReaderCallback,%20int,%20android.os.Bundle)).

The `Ndef` API reads structured tag messages off the main thread. It can return an
empty message or fail when a tag leaves, a read is malformed or IO is cancelled;
closing its connection from another thread cancels a blocked read. Those outcomes
need separate states and cleanup. [Ndef reference](https://developer.android.com/reference/android/nfc/tech/Ndef#getNdefMessage()).

NDEF message bytes can be serialized for transport without executing their
contents. Android's serialization normalizes record encoding, so it should be
described as record delivery, not a byte-identical dump of physical tag memory.
[NdefMessage reference](https://developer.android.com/reference/android/nfc/NdefMessage#toByteArray()).
Non-NDEF technologies need their own protocol handling; tag writing and card
emulation are separate operations, outside the selected read-only use case.
[Advanced NFC overview](https://developer.android.com/develop/connectivity/nfc/advanced-nfc).

## Proposed first version

The computer's NFC controls explicitly request Start/Stop for the selected tablet.
The tablet exposes its active reader session and Stop action while Blent is
visible. Launch, reconnect, settings Apply and returning from the background do
not silently restart scanning. Stale callbacks cannot publish into a replacement
session, and a replacement waits for native retirement, following the ownership
contracts already used by camera/audio sharing.

Deliver standard NDEF records to a read-only GUI list and an explicit CLI JSON
output. The GUI offers deliberate Copy/Save actions. Preserve record type,
identifier and payload as bounded binary fields; decoded text/URI previews are
optional interpretations, with raw fields retained. Never open a URI, execute
content, inject keystrokes or log tag payloads automatically. Clear pending records
on Stop/disconnect; saving is an explicit user action. A generic PC/SC or USB NFC
device is not supplied by Android reader mode and is not promised by this plan.

Proposed configurable limits are 64 records and 64 KiB serialized payload per
message, an eight-message queue and a two-second read deadline. Reject a message
atomically if a bound is exceeded; report overflow rather than silently presenting
a partial message. Check Android's message length before serialization and enforce
independent receiver bounds. Framework-created tag objects are not an application
allocation guarantee. Native timeout/close behavior must be tested on the tablet.

## Implementation dependencies and acceptance

The [Tablet NFC sharing backlog](../TODO.md#tablet-nfc-sharing) tracks the
overall feature (T1665), the bounded reading contract (T1666), the Android
reader (T1667), host delivery (T1668) and desktop controls (T1904). It records
the dependencies and acceptance requirements for each step.

Physical acceptance requires identified tag fixtures and an authorized
host/tablet window. Compare the delivered records, remove a tag during
reading, stop and reconnect, and verify reader retirement without writing
or formatting a tag.
