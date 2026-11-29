# T846 connection contract and integration boundary

## Connection in plain language

Direct USB lets the computer and tablet share one authenticated cable connection
without Android debugging. Pairing proves which peer is connected; it does not
start a camera or microphone. Each media resource needs its own current consent,
permission and admitted session. Stopping one resource leaves the others independent.

```mermaid
flowchart LR
    Cable[Discover selected USB device] --> Choice[Approve exact peer identity]
    Choice --> TLS[Verify mutual TLS authentication]
    TLS --> Window[Agree bounded receive capacity]
    Window --> Offer[Offer one media resource]
    Offer --> Consent[Current local consent and permission]
    Consent --> Commit[Prepare and commit resource]
    Commit --> Media[Transfer admitted media]
```

Linux and Android implement display, camera, microphone and speakers. Selected
API 36 tablet trials qualify pairing, camera and both audio directions within
the recorded conditions below. Direct USB display/touch and broader joined
qualification remain incomplete. Other devices and older native providers are
not certified by those results. Windows direct USB is unsupported; macOS is declined.

### Find the contract you need

| Topic | Start here |
| --- | --- |
| Wire bytes, credit and queue bounds | [Domain layer](#implemented-domain-layer) |
| Peer identity, approval and native ownership | [Discovery](#discovery-approval-and-native-ownership) |
| Resource admission and revocation | [Management policy](#implemented-management-activation-policy-t851), [record schema](#implemented-management-record-version-1-t850) |
| Host broker and local endpoints | [Linux broker](#t853-on-demand-linux-broker-composition) |
| Android native workers and control IPC | [Session runner](#t883-bounded-android-native-session-runner), [private process](#t884-private-android-connection-process-and-control-boundary) |
| Pairing presentation | [Android](#t892t893-production-android-pairing-presentation), [host](#t894-production-host-pairing-controls) |
| Display routing and cleanup | [Android display](#t907-android-activity-display-routing), [Linux display](#t908-linux-daemon-display-integration) |
| Camera and audio | [Camera consent](#t934-camera-consent-ownership), [shared consent](#shared-original-owner-android-consent-t982), [duplex checks](#t1000-automated-joined-duplex-isolation-2026-10-11) |

### Terms used below

- **Lease:** permission bound to one original owner and resource. Equal-looking
  identifiers from another connection cannot recreate it.
- **Credit:** permission to send a bounded number of bytes. Bytes remain charged
  until the actual consumer releases them.
- **Borrow:** temporary access to another owner's storage or handle. The owner
  cannot free or reuse it while that access remains outstanding.
- **Admission:** permission to start work after reserving its capacity.
- **Revocation:** immediate withdrawal of permission to do new work.
- **Retirement:** confirmed completion of the original work and cleanup. A timeout,
  UI status, cancel request or closed socket alone does not establish it.
- **Quarantine:** retain an uncertain owner and its capacity until retirement is
  proven. Other independent resources can continue.

```mermaid
flowchart LR
    Revoke[Revoke authority] --> Cutoff[Reject new work]
    Cutoff --> Local[Retire original local workers and borrows]
    Cutoff --> Peer[Settle required peer terminal exchange]
    Local --> Join[Join all required evidence]
    Peer --> Join
    Join --> Reuse[Release capacity for replacement]
```

Link loss waives peer settlement only where the contract says so. It never waives
local native cleanup. Uncertain evidence keeps the original capacity reserved.

### Current evidence and historical details

The expandable records preserve exact schemas, independent requirements and
implementation evidence. “Pending”, “now”, capability masks and test counts inside
milestone records describe that milestone, unless explicitly updated there.
Use the current summary here and [TODO.md](../../TODO.md) for current status.
Retired tracking is not completed acceptance; this reference does not reopen it.


<details>
<summary>Selected-device evidence and limits, updated through October 21</summary>


Current Android composition advertises display, camera, microphone and speakers
(mask 15) under T932/T978/T998. Linux display T908, camera T933, and both typed
USB audio directions T979/T999 are implemented. Original consent, permission,
native consumer ownership and independent resource retirement remain required;
T1000 qualifies joined automated duplex fixtures. Host and Android pairing and
media controls are implemented. Production trials on the API 36 RugKing Pad 2 Pro
have delivered debugging-off USB camera frames, microphone PCM and audible
speaker tones. Software-only reconnect, saved trust and fresh local media consent
also passed; [T1237](artifacts/2026-10-21-t1237/README.md) retains that scoped
evidence. The [T1238 current-build comparison](artifacts/2026-10-21-media-acceptance/T1238/README.md)
now verifies separate original camera/audio worker retirement after debugging-off
hot reconnect, before debugging restoration. Earlier uninstrumented Stop reports
have no established cause. Selected-device camera T858, speaker T860 and
microphone/duplex T859 acceptance now pass. [Selected-device pairing T855](artifacts/2026-10-21-pairing-acceptance/T855/README.md)
also passes after T1251's 236 host and 129 Android cases and T1252's physical
saved-list/Forget/denial/remembered-approval, debugging-off persisted reconnect
and original-peer revocation checks. Original native workers retire before
debugging restoration; independent new reads confirm saved trust removal.
Denial can leave the other endpoint within its own approval/readiness window;
local link removal alone is not native retirement evidence. Broader joined T846
qualification remains unfinished.
Direct USB display/touch qualification T857 and other devices/providers remain
separate. Synthetic native results never establish physical or acoustic support.

Earlier milestone sections record historical implementation state, dependencies
and scoped validation at that milestone. Later implementation sections supersede
then-pending work; their historical counts never imply current whole-project
coverage or physical support. Current code and the explicit summary above govern
implemented behavior.

</details>

<details>
<summary>Wire reference: envelope, credits and fair scheduling</summary>


## Implemented domain layer

`common/src/connection/` and Android `com.blent.connection` implement the same
bounded envelope, duplex credit state, fair multiplexer, public identity discovery and pairing authority state machine. These are
portable domain components; native production composition is described below.
Their constructors and wire values alone confer no pairing or media authority.

The native synthetic USB trial is recorded separately in
[the accessory feasibility review](2026-10-10-t846-usb-prototype.md).

### Envelope version 1

Every envelope has a fixed 40-byte big-endian header. Decode validates the whole
header before accepting a payload length; encode validates before changing output.
Unknown kinds/channels/versions, nonzero reserved fields, out-of-range counters
and inconsistent body fields are rejected. Header parsing provides **no peer
authentication, pairing approval, camera permission or microphone permission**.

| Offset | Bytes | Field |
| --- | --- | --- |
| 0 | 4 | ASCII `BLNT` |
| 4 | 1 | Version `1` |
| 5 | 1 | Kind: DATA=0, CREDIT=1, CLOSE=2, RESET=3 |
| 6 | 1 | Channel: control=1, display=2, camera=3, microphone=4, speaker=5, management=6 |
| 7 | 1 | Reserved, must be zero |
| 8 | 8 | Session, 1 through signed 64-bit maximum |
| 16 | 8 | Channel generation, same range |
| 24 | 8 | Sequence, 0 through signed 64-bit maximum |
| 32 | 4 | Payload byte length |
| 36 | 4 | Granted credit bytes |

DATA has 1..65,536 payload bytes and zero credit. CREDIT has no payload and grants
1..1,048,576 bytes. CLOSE/RESET carry neither payload nor credit. The current flow
owner treats either terminal kind as immediate revocation of both channel directions.
Already granted peer traffic drains without delivery until the peer terminal.
Replacement requires both terminals, the writer and local consumer to have retired,
and a strictly newer generation agreed through authenticated management. Channel IDs describe roles, not
permissions or independently supported native backends.

### Credits, consumption and retirement

A flow starts with zero credit in each direction. Sending CREDIT reserves receive
capacity. Receiving DATA debits that credit and retains the received byte count;
arrival alone does not free capacity. Only consumer release permits regranting
those bytes. CREDIT overflow, unsolicited DATA, wrong session/channel/generation,
duplicate/out-of-order sequence and post-retirement traffic are rejected without
changing state. Counters never wrap. Capacity is configurable from 1 byte to
1 MiB per direction per channel; adapters must choose useful defaults and expose
user-facing capacity options with their tradeoffs when enabled.

A single connection owner serializes flow operations. It validates an incoming
header before reading its body into already reserved storage. A truncated body
retires that stream. It reserves bounded writer capacity **before** committing
`Flow.send`; cancellation is allowed before commitment. After sequence/credit
commitment, a failed or partial physical write retires the generation rather than
refunding bytes which the peer may already have received.

### Fair payload scheduling and ownership

Each channel has a FIFO with independently configurable byte capacity (up to 1 MiB)
and message capacity (up to 1,024). Limits cover both payload allocations and
message-count overhead. Rust charges the vector's allocation capacity until its
last slice is consumed; Android charges the entire array. Successful admission
transfers ownership. Rejection returns ownership unchanged. Android adapters must
not mutate an admitted array or retain a slice beyond its writer reservation.

Round-robin scheduling considers at most six channels, skips channels without
credit and returns a bounded slice, limited by credit, remaining bytes and a
configurable 1..65,536-byte quantum. It borrows the original buffer without a
staging copy. Only one writer reservation exists. Successful completion advances
it; unsent cancellation preserves bytes. Clearing its channel before writer
retirement is rejected. A blocked media consumer exhausts only its own credits;
other channels remain eligible. Physical USB failure still affects the shared
link and requires bounded native supervision, not a claim of independent cables.

The scheduler carries DATA only. T849 starts only the Management channel active.
Each resource channel rejects offers, releases and incoming DATA/CREDIT until its
current generation is explicitly activated. Terminal closure/drain remains valid;
replacement resets activation and grants no credit. The synthetic probe explicitly
activates its test channels after authentication; this is not production media
consent. The multiplexer reserves one coalesced credit
and terminal notification per channel independently of DATA credit. It alternates
metadata and DATA and rotates metadata across channels. Sequences are assigned at
reservation; metadata cannot reorder already committed payloads. Failed writes
poison the physical connection rather than retry potentially transmitted bytes.

</details>

<details>
<summary>Authentication, discovery and bounded native ownership</summary>


## Discovery, approval and native ownership

The bounded eight-byte `BLPA` discovery header identifies version, endpoint role
and a 1..4096-byte public certificate. Discovery is untrusted. The pairing state
machine binds approval and subsequent TLS proof to an exact certificate fingerprint
and epoch; stale callbacks, deadline expiry and revoked leases cannot authorize
streams. Cancellation enters Closing, with no replacement until native retirement.
Persistent trust storage and production approval UI are implemented under
T868/T892/T893; selected-device T855 qualification is linked in the current
evidence summary above.

After local approval, each peer sends the eight-byte `BLPR` readiness marker
(version 1, endpoint role, two reserved zero bytes), then validates the peer's
marker before starting the selected TLS deadline (ten seconds by default).
Readiness is untrusted
scheduling information, never authentication or permission. Android bounds it by
the original approval deadline; the host candidate uses the selected approval
coordination budget, default 120 seconds, and its caller must recheck pairing
authority after authentication. A permanent
regression models twelve seconds of approval skew without consuming the TLS budget.

Linux uses one supervised `blent-usb-io` process per physical USB path, with a
per-port ownership lock and two fixed 64 KiB buffers. `host/accessory/` holds the
native adapter extracted from the historical synthetic probe. The Rust owner
reuses `OwnedChild` retirement/quarantine; requesting termination is not retirement.
Its discovery/setup boundary bounds parsing and handshake before exposing a
verified stream to the authority owner.

Android uses a non-exportable P-256 AndroidKeyStore identity under a fail-fast
cross-process file lock. Keys permit SHA256 and NONE digest use because stock
Conscrypt signs already-hashed TLS inputs using NONEwithECDSA. Loading an identity
proves both signature modes; an incompatible persisted key fails before USB open,
without silent deletion or rotation. Existing malformed or partial identities fail
without silent rotation. Stock TLS receives its key through a focused key manager.
`AndroidAccessoryPorts` owns duplicated descriptors; `SocketBridge` verifies a
private loopback socket pair and pumps two bounded buffers for stock socket-based
TLS. Both sockets enable TCP_NODELAY to avoid small-record delays. Linux terminates
packet-aligned USB OUT chunks with an explicit zero-length transfer so Android's
larger gadget read can complete. Both changes have permanent failing-before/passing-after
regressions, including invalid packet sizes and socket-setting rollback. It retains retirement responsibility through startup/close failures and
blocked native I/O. Absolute native deadlines remain the process supervisor's job.
The profile-only encrypted probe composes these adapters. The Android 16 native
provider and duplex transfer pass the diagnostic trial below. Debugging-off synthetic qualification also passes (below); selected production
qualification and its remaining limits are listed above.

## Experimental authentication adapters

Opt-in host `accessory-transport` and Android `SecureConnection` use stock TLS
with mutual certificate authentication, exact approved leaf-certificate pins,
and an authenticated protocol preface; API 29+ also requires `blent-usb/1` ALPN. These adapters require an approved certificate from their
caller; parsing a certificate does not grant approval. Persistent trust, explicit
revocation policy and authenticated admission are implemented under T868/T852 below.
The Linux broker runtime, production approval UI and Android connection service
are implemented under T853/T854/T892/T893. Broader physical application
qualification remains incomplete; selected T855 pairing evidence is linked above. The optional Cargo
feature uses cached dependencies; all pre-existing locked package versions are
preserved. New cached crypto dependency notices and archive checksums are retained in
`licenses/accessory-transport/`, included by the existing distribution-docs list.

The Rust adapter bounds the whole handshake with its selected budget, default
ten seconds. Android's temporary
ten-second socket read timeout bounds individual handshake reads only; an isolated
worker supervisor must additionally enforce an absolute handshake/write/close
bound. Android restores the caller's read timeout after authentication. Permanent
T846 regression first reproduced the leaked handshake timeout, then passed for
both default zero and a nonzero timeout after the fix.

Current local tests exercise Rust-to-Rust, JVM-to-JVM and actual Rust-to-Android
JVM adapter interoperability, rejected peer pins, protocol mismatches, malformed
certificates and cleanup. API 27/28 uses the authenticated preface without public
ALPN calls. JVM coverage does not establish native Android provider behavior. The separate
Android 16 device trial below establishes that provider only; API 27/28 native
provider qualification remains unavailable.

## Validation

Shared `testdata/connection-v1.json` and `connection-flow-v1.json` are independent
cross-language byte and state-transition expectations. Permanent normal suites
also exercise invalid header extents/fields, 4,096 bounded header mutations,
1,024 duplex release/regrant rounds, 4,096 queue admission/cancellation rounds,
retained allocation limits, zero-copy identity, channel starvation prevention,
stale generations and sequence exhaustion. Tests do not equate CRCs or IDs with
cryptographic authentication.

Review found inconsistent handling of oversized scheduling credits: Rust reserved
a payload while Kotlin rejected the input. A permanent Rust regression reproduced
that behavior before the fix. Rust now reports an explicit error before mutating
writer state, matching Android rejection. Both reject credits above 1 MiB.

Per-function native LLVM/JaCoCo evidence is collected for this new scope. T848
tracks an existing inventory gap for authored Kotlin primary constructor/init
bodies; their JaCoCo constructor counters are additionally checked directly.
A scoped pass is not a whole-project or physical-backend coverage claim.

</details>

<details>
<summary>October 10 synthetic encrypted transport measurements</summary>


## Native encrypted diagnostic trial

On October 10, the Linux host and Android 16 tablet completed 4,096 mutually
TLS-authenticated synthetic echoes across six channels: 58,803,628 payload bytes
per direction in 16.158 seconds. Both reported success; the tablet additionally
confirmed the host's final receipt, drained TLS close notification and actual
native bridge thread retirement. USB identity was `18d1:2d01`: debugging remained
enabled for direct diagnostics. This is not debugging-off acceptance or production
media qualification. Raw journals and source hashes are retained with the
[connection evidence](artifacts/2026-10-10-t846/connection/README.md).

| Payload bytes | Samples | Median echo RTT (ms) | p95 RTT (ms) |
| --- | --- | --- | --- |
| 1 | 684 | 1.851 | 2.838 |
| 64 | 684 | 1.808 | 2.648 |
| 512 | 684 | 1.892 | 2.690 |
| 4,096 | 684 | 2.237 | 3.068 |
| 16,384 | 682 | 4.092 | 5.186 |
| 65,536 | 678 | 9.444 | 11.918 |

The same installed profile build then completed all 4,096 encrypted echoes with
USB debugging disabled in 16.498 seconds. The host observed `18d1:2d00`, one
accessory interface and no ADB interface; it received the final TLS close
notification. Payload totals remained 58,803,628 bytes each direction. Median
RTTs were 1.929, 1.870, 1.991, 2.354, 4.122 and 9.409 ms for the six payload
sizes above. The tablet's saved result and progress journal independently confirm the host
receipt and actual native bridge retirement; both trials used source ID
`93eb9703c1b39cf7dbb380613e35d70e4dfd04ed84565b94e190fc94cb758918:profile`. This proves encrypted accessory-only synthetic transport,
not display, camera, microphone or speaker operation.

These are stop-and-wait synthetic measurements, not rendering latency or maximum
throughput. An earlier 71-echo partial run had 40–80 ms delays and then timed out
reading a payload. TCP_NODELAY and USB termination were changed together; this
trial does not isolate their individual performance effects or compare against ADB.

</details>

<details>
<summary>Original delivery sequence and historical dependencies</summary>


## Delivery milestones after decomposition

T846 previously combined transport research, security, production routing, all media,
packaging and acceptance. These are separate deliverables in `TODO.md`; splitting
them does not count as finishing them. Current production still uses ADB. The
transport foundation is committed at `ffdef93b`; native evidence proves encrypted
synthetic transfer without debugging, not media integration. T849 adds the explicit
activation prerequisite with its own regressions and commit.

| Item | Deliverable | Main prerequisites |
| --- | --- | --- |
| T849 | Explicit channel activation and replacement gate | Transport foundation |
| T850 | Bounded typed management records and incremental parsing | Existing framing |
| T851 | Resource transactions, leases and revocation policy | T849, T850 |
| T856 | Transport-independent peer identities and leased local routes | Existing attachment/media contracts |
| T867 | Durable host identity (implemented Linux adapter) | Existing stock TLS identity validation |
| T868 | Bounded authenticated peer-trust persistence on both sides | T867 storage patterns, existing pairing contracts |
| T852 | Compose stored identities and trust with authenticated pairing | T867, T868 |
| T871 | Local registration contract and Linux descriptor adapter (implemented) | T856 |
| T873 | Cancellation-safe bounded frame driver (implemented) | T849 |
| T872 | Authenticated host resource runtime and retirement barriers (implemented) | T849–T852, T871, T873 |
| T853 | On-demand Linux host broker and client composition (implemented) | T852, T871–T879 |
| T881 | Android bounded framing and BLCP negotiation (implemented) | T849, T875 |
| T882 | Android tablet resource-session and leased-buffer boundary (implemented) | T881, T849–T851 |
| T883 | Bounded Android native session runner (implemented) | T881, T882 |
| T884 | Private Android connection process and IPC (implemented) | T883 |
| T886 | Authenticated Android setup owner (implemented) | T884, T851, T856 |
| T887 | Android accessory selection/permission/opening (implemented) | T884 |
| T888 | Authenticated Android runtime supervision (implemented) | T886, T883 |
| T889 | Supervised Android USB admission (implemented) | T887 |
| T890 | Configured connection shutdown budgets (implemented) | T884 |
| T854 | Production Android accessory/setup composition (implemented) | T888–T890, T884 |
| T855 | Production approve/deny/remember/revoke presentation | T852–T854 |
| T857 | Display and touch/mouse integration | T853–T856 |
| T858 | Independent camera integration; second user-visible milestone | T857 routing; maintainer priority after working display |
| T860 | Independent speaker integration | T857 routing; establishes shared audio adapter |
| T859 | Independent microphone integration | T860 shared audio adapter, T858 consent/uplink patterns |
| T862 | Integrated failure, isolation and reconnect qualification | T855–T860 |
| T846 | Local-build debugging-off media acceptance and matched measurements | Above integration and qualification; T861 not required |
| T861 | Deferred by maintainer: native helper/broker and APK packaging | Resume only on explicit request |
| T863 | API 27/28 native accessory/TLS qualification | Missing suitable native device/runner |

The next user-visible milestone is production display plus touch without ADB
(T857). The maintainer explicitly selected webcam second (T858), followed by
speakers (T860) and microphone (T859). Speaker delivery establishes the shared
audio adapter; microphone reuses it and the camera consent/uplink pattern.
Run lifecycle/failure regressions with each feature and finish concurrent-resource
qualification under T862 before final measured acceptance. Packaging T861 was deferred by the maintainer on October 10 and does
not block local-build implementation or acceptance; no release packaging pass is
claimed. API 27/28 JVM tests do not satisfy T863; its missing physical provider
validation is explicit. No completion percentage or release date is inferred from
item counts: Android service, presentation, lifecycle and media integration remain substantial work.

</details>

<details>
<summary>Resource admission, retirement and management wire schema</summary>


### Implemented management activation policy (T851)

The T850 management record schema and T851 portable resource policy are implemented;
the host broker adapter is implemented under T853; Android worker integration remains pending. The schema carries
bounded capability, Offer, Prepared, Commit, Result and Revoke records; remote
records never contain arbitrary host addresses, ports or paths. Each resource
has at most one bounded pending transaction. A display resource jointly owns its
control and display channels; camera, microphone and speaker own separate leases.
A local lease binds authenticated peer, local connection epoch, resource,
channel generation and registration owner. Wire IDs alone grant no authority.

Prepared enables no traffic. On the sender, the entire Commit record must finish
writing and its borrow must retire before the serialized owner installs the agreed
generation and activates channels. On the receiver, processing the complete Commit
installs that generation before another envelope is dispatched. Revoked/expired
transactions install it closed for draining, without granting credit or authority. Peer
events arriving before sender completion handling stay bounded and queued; an
independent completion callback must not race activation. New-generation CREDIT
cannot overtake this barrier. Revocation invalidates authority before worker
cleanup; replacement still requires actual ownership retirement.

`common/src/connection/resources{.rs,/}` and Android `ConnectionResources` retain
exactly four slots. Each lease binds the authenticated connection ticket (peer and
local epoch), resource, host-allocated request/generation, and local registration
owner. Adapters construct the policy only after verified pairing, recheck the exact
lease after asynchronous work, and disconnect it before dispatching callbacks after
link/trust loss. Wire identifiers alone cannot supply local registration authority.

The host offers a resource. The tablet may report PermissionRequired once without
extending the original 1..600,000 ms negotiation deadline. After local permission
and preparation, it commits Prepared to bounded FIFO management output. The host
starts Commit only after receiving Prepared. A separate whole-record completion
callback establishes the installation barrier. The tablet's Result(Admitted) grants
a current lease; this is not evidence that rendering or media playback works.
Pre-Prepared rejection uses Unavailable, PermissionDenied, Busy or Failed. Failure
after Prepared uses Revoke. Duplicate/out-of-order operations and stale callbacks
are rejected before mutating authority; valid late peer responses drain without
restoring a revoked lease.

The host coordinates terminal settlement. Either side can revoke immediately, but
the host must finish any started Commit before sending its Revoke. A tablet that
already cancelled still accepts the preceding expected Commit, installs its agreed
generation closed, and drains in-flight credit. It never starts media. Once the
tablet receives host Revoke, no later Commit is valid. Result(Revoked) is reserved
exclusively for the tablet's final acknowledgement; using it as an unsolicited
rejection could confuse an earlier queued result with settlement proof.

The tablet may queue that acknowledgement only after its native owner and, when
installed, all resource channel consumers/writers and both terminals actually
retire. It retains its tombstone until the entire acknowledgement finishes writing.
The host processes that response behind its own whole-Revoke write barrier and
also waits for local actual retirement before freeing its slot. Display includes
both control and display channels. A kill request, deadline or UI dismissal does
not establish retirement. A stuck owner retains only its resource's slot; other
resources continue. Link loss waives peer settlement, but still requires actual
local native/borrow retirement. The disconnected policy cannot admit another offer.

Never-installed attempts retain the mux's untouched inactive generation; only the
request advances. Installed and fully retired attempts advance the generation.
Counters exhaust without wrapping. Adapter output admission must be reserved before
outgoing transitions, earlier records cannot be reordered through cancellation,
and failed/partial writes disconnect rather than roll back possibly transmitted
state. These are explicit production adapter obligations under T853/T854.
[Retained T851 validation](artifacts/2026-10-10-t851/README.md) includes actual
mux composition in both languages; it does not establish production media support.

### Implemented management record version 1 (T850)

`common/src/connection/management{.rs,/}` and Android `ConnectionManagement`,
`ManagementProfiles` and `ManagementDecoder` define the independent contract.
`testdata/connection-management-v1.json` supplies shared valid/invalid vectors.
One decoder owns a fixed 284-byte scratch buffer; each feed consumes at most one
complete record and returns its exact consumed byte count. Callers retain any
coalesced remainder. Header validation precedes body consumption. Malformed input
poisons the decoder; truncated EOF and reuse after EOF fail without resynchronizing.
Neither mux DATA boundaries nor queued-buffer boundaries delimit records.

The fixed 28-byte big-endian header is `BLMG`, version 1, one-byte operation,
one-byte resource, a zero reserved byte, 64-bit request, 64-bit generation and
32-bit body length. Resource IDs are display session=1 (control+display), camera=2,
microphone=3 and speakers=4. Except capabilities, request/generation are positive
signed-64-bit-range values. Unknown operations, resources and reserved bits fail.

| Operation | Code | Exact body |
| --- | --- | --- |
| Capabilities | 0 | One byte, four resource capability bits; resource/request/generation all zero |
| Offer | 1 | 32 credential bytes plus resource-specific profile |
| Prepared | 2 | Empty |
| Commit | 3 | Empty |
| Result | 4 | One outcome byte, 0 through 6 |
| Revoke | 5 | One reason byte, 0 through 4 |

Display has no extra profile bytes. Camera has 13: width/height as u16, fps as u8,
bitrate/minimum bitrate/freshness milliseconds as u16, lens as u8, then flags
(background bit 0, adaptive bitrate bit 1). Dimensions must be even within
160–1920 by 120–1080, fps 5–30, bitrates 256–20000 kbit/s, freshness 50–2000 ms
and lens 0/1. Host-side rotation and mirroring stay local. Audio has four profile
bytes: processing 1/2, u16 buffer milliseconds (20–200, steps of 10), boolean
background 0/1. Direction follows resource; profile/resource mismatches fail.

Outcomes in order are admitted, unavailable, permission required, permission
denied, busy, revoked and failed. Reasons are requested, connection lost, worker
failed, timed out and permission revoked. Admitted does not mean streaming.
Credential storage is privately owned and omitted from diagnostic formatting;
no remote endpoint address, port, path or executable is representable.

[Retained T850 validation](artifacts/2026-10-10-t850/README.md) proves codecs and
bounded parsing only. Brokers still must supply authenticated identity, enforce
leases/permissions and perform actual resource preparation and retirement.

</details>

<details>
<summary>Original integration plan, local routes and TLS adapter contract</summary>


## Remaining integration and acceptance

1. Wire implemented identity, approval and authenticated transport contracts into
   persistent trust adapters and production UI. Explicit approval and revocation
   must precede media/control authority. Native-helper packaging is deferred under
   T861 and does not gate local-build integration/testing.
2. Qualify native duplex I/O and worker supervision. Preserve quarantine until
   actual native ownership ends, including blocked provider calls, reads and closes.
3. Adapt current local stream endpoints and attachment epochs, leaving media
   contracts and isolated display/camera/audio workers independent of USB APIs.
   Preserve optional ADB fallback and label unvalidated backends unsupported.
4. With debugging disabled, validate display/render acknowledgements, touch,
   webcam, microphone and speaker output separately and concurrently. Respect
   actual Android camera/microphone permission denial and revocation. Require
   audio continuity, camera correctness, independent channel stall/death recovery,
   mid-transfer unplug/reconnect and malformed-input regressions.
5. Compare matched rendering latency, CPU, memory and charging under the selected
   capacities. The successful echo trial establishes none of those media results.

### Portable local routes and peer metadata (T856)

`common::connection::routes` separates observed attachment continuity from an
authenticated certificate identity. ADB's `device:` profile-prefix interpretation
and transport classification live in `host/src/attachment/adb.rs`; the attachment
owner consumes explicit identity/profile metadata and a portable USB/network link.
Existing ADB profile keys remain unchanged. Native profiles use a separate
`certificate:<fingerprint>` key; no serial-to-certificate identity alias is guessed.
Route handoffs still invalidate accepted leases before forwarding/metadata changes.

The local `RouteClaims` contract admits 1..1024 registrations at the configured
capacity, each with one to five distinct local ports. A bounded ordered map indexes
port ownership and registrations. Admission rejects overlapping ports, duplicate
owners and invalid port/owner bounds without consuming a revision. Revocation
immediately invalidates a claim; reuse requires actual listener/bridge retirement.
Revisions never wrap. This registry does not bind sockets or authenticate IPC;
the T853 broker must own one registry per local network namespace and still bind
each exact endpoint exclusively through its OS adapter.

Android `DisplayRoutes` carries an immutable local revision, credential and distinct
video/control ports through the display interface and private worker IPC. The ADB
adapter alone selects the existing 8890/8891 defaults. Transports construct loopback
socket addresses from the selected local ports and snapshot credentials with the
same connection attempt. Explicit route replacement invalidates old generations;
null routes disable reconnection instead of silently selecting ADB. The revision is
a local registration value, not TLS proof: T854/T857 must map it to a current T851
lease before publishing native routes. Private IPC validates positive integer
revisions/ports and rejects fractional, string or overflowing numbers.

The earlier T864 regression fixes a separate credential race: a pending old control
socket can no longer authenticate with a token published for its replacement.
Native service listeners, production route selection and pairing presentation remain
T853–T857 work. Interface injection does not enable ADB-free production display.

### Concrete broker and media integration

One on-demand per-user connection broker owns each authenticated accessory peer,
independently of display capture. Linux display discovery currently lives in
`host/src/monitor.rs` and `discovery.rs`; `usb/monitor.rs` is the Windows preview.
Camera/audio controllers run separately in GUI/CLI processes, so making the
accessory owner a child of the display session would break camera/audio use
without a display. Native USB ownership belongs to a supervised broker worker;
local registrations use an authenticated OS IPC adapter. Preserve one physical
owner and retain its admission until native retirement is confirmed.

Define independent `PeerId`, `ConnectionLease` (identity, generation, capabilities,
revocation), `ChannelRegistration` (channel, generation, bounded capacity),
`MediaInvitation`, `SessionControl` and `LocalChannelEndpoint` contracts. OS
adapters own sockets/descriptors, never the domain requests. The broker exposes
observe/approve/revoke-peer, register/open/retire-channel and invite/result
operations. Registration authorizes only a caller-owned local endpoint; remote
peers must never select arbitrary host addresses/ports. Each media caller owns
its channel lease; physical link loss revokes all leases for that connection,
while a media worker failure retires only its resource/channel.

The smallest integration retains existing media protocols behind bounded local
bridges, with tokens protecting the local endpoints as well as authenticated TLS
protecting the physical link. This adds socket buffering/copies; measure those
costs before deciding on direct stream/descriptor adapters. Relevant boundaries:

- Host display/control: `session_core.rs::{Spec,Prepared,Runtime}`,
  `stream.rs::StreamServer`, `input.rs::InputServer`, and
  `monitor/preparation.rs`. Replace ADB-specific route preparation through an
  explicit adapter; retain attachment leases, authentication and capture gates.
- Host camera: `camera.rs::{run_native,Session::invited}` and
  `camera/bridge.rs::Bridge`. Extract channel registration/invitation behind a
  shared interface, leaving FFmpeg/output ownership unchanged.
- Host audio: `audio.rs::{run,invited,invite}` uses the same registration contract;
  microphone and speaker channels remain independently owned. Preserve manual
  start, bounded PipeWire workers and their actual retirement checks.
- Android routing: inject endpoint/lease contracts into `VideoTransport`,
  `ControlSession`, `CameraWire`, `AudioCapture` and `AudioPlayback` rather than
  assuming fixed localhost ports. Extend `MediaTask.Display`, `MediaTaskJson`,
  `RemoteDisplay` and `LocalMediaRuns` at their adapter boundaries. Keep separate
  display/camera/microphone/speaker processes; do not move media bytes over Binder.
- Android authority: a private connection-worker service publishes authenticated
  state and validated invitations to `SessionCoordinator`, `CameraBinding` and
  `AudioBinding`. Existing DUMP-protected receivers stay ADB adapters. Pairing is
  not camera/microphone permission, and native accessory metadata is not identity.
- Pairing UI: a separate connection/pairing presentation in Android `MainActivity`
  and the host GUI connection/general panel observes broker state. Approval and
  revocation name the authenticated certificate fingerprint and peer; dedicated
  persistence adapters store trust. Never infer approval from cable attachment.

Connection management cannot be inserted into the existing control WebSocket's
raw byte stream. Define bounded, distinguishable management framing or a typed
control adapter before multiplexing invitations and application control. Terminal
handshake semantics must allow already-in-flight peer envelopes to drain without
reviving retired authority or terminating unrelated channels.

Explicit revocation is required: `SessionCoordinator.applyToken` returns for a
null saved token, so clearing `Prefs.hostToken` does not retire live display or
control. `AudioBinding` consumes invitations by setting their flow to null, so a
null invitation does not stop active audio either. Add generation-scoped revoke
operations that stop the affected session/resource and reject queued callbacks.
`CameraBinding` already retires on null endpoint, but its transport must still
check the connection lease. Preserve `Attachment::Lease`, `ResourceLane`,
`AndroidWorkerRun` and worker-death quarantine rather than admitting replacements
on timeouts alone.

Integrate working display/control first, webcam second, then speakers and microphone,
following the maintainer’s October 10 priority. Each item
includes independent lifecycle and debugging-off acceptance; T862 completes
concurrent-resource failure acceptance and T846 matched final measurements. Keep optional
ADB selection; native backend acceptance and full feature parity remain pending.


### Authenticated protocol selection and cross-language TLS

The experimental TLS adapters now support API 27/28 without calling unavailable
public ALPN methods. All peers exchange exactly ten authenticated bytes,
`42 4c 45 4e 54 55 53 42 00 01` (`BLENTUSB`, zero, version one), after mutual
certificate verification and exact approved-peer pin checks. The independent
`testdata/connection-tls/protocol-v1.bin` fixture fixes those bytes. Each side
writes/flushes its preface and then checks the entire peer preface before exposing
application streams. Missing, truncated or mismatched prefixes fail closed.

Android API 29+ continues to offer and require `blent-usb/1` ALPN. API 27/28 uses
available TLS 1.2/1.3 protocols and the authenticated preface; Rust permits absent
ALPN only through the same preface gate and rejects a negotiated different
protocol. Rust's single selected deadline (ten seconds by default) covers
handshake, peer proof and preface, including a silent peer after successful TLS. Android restores the
caller's read timeout after setup; absolute native handshake/write/close
supervision still belongs to the isolated connection worker and is not supplied
by a per-read socket timeout.

Permanent normal Rust/JVM tests include API eligibility, mutual authentication,
wrong identities, wrong/missing/truncated/versioned prefaces, bounded mutations,
sequence-free exact preface consumption, caller timeout preservation and both
Rust endpoint roles' complete setup deadlines. API 27 Robolectric runs establish
owned API-branch behavior with the local JVM TLS provider; they do not qualify a
physical Android 8.1 provider or native accessory lifecycle.

The normal tooling test `scripts/tests/test_secure_connection_interop.py` builds
`host/examples/secure_connection_fixture.rs` offline with `accessory-transport`,
then executes the explicit `:app:tlsInteropTest` Gradle task. The task runs the
maintained Android `SecureConnection` against the maintained Rust `accept` path
at Robolectric API 27 and 34, including wrong pinned identity and a fault-injected
wrong authenticated preface. The fixture binds an ephemeral loopback port, uses
only committed public test identities and has an absolute twenty-second lifetime.
The orchestrator bounds command/process lifetimes and preserves failure output.
Missing prerequisites fail this test; it has no conditional skips. Ordinary JVM
unit tests remain Rust-independent: this integration class is compiled with their
friend paths but executed only by its dedicated task and normal tooling driver.
No production APK includes the fixture or integration class.

This establishes real Rust/JSSE adapter interoperability, not physical Android
TLS-provider or USB acceptance. Native API 27/28 checks, persisted trust/UI,
revocation and full channel/media integration remain T846 work.

</details>

<details>
<summary>Host identity, trust, registration and Linux broker reference</summary>


## T867 durable host identity

`secure_connection::identity_store` implements bounded certificate/key persistence
behind an independent storage interface. Its Linux adapter holds an exclusive stable
lock in a descriptor-pinned private directory. A durable pending record precedes
generation; complete state is synced and atomically published without replacement.
T1636 now finishes a complete interrupted identity only after parsing its original
certificate and matching private key; publication never replaces an existing file.
Malformed, unsafe or conflicting state fails closed for explicit repair. Confirmed
identity reset holds both identity and trust locks and durably removes all approvals
bound to the former key before allowing new initialization. Interrupted resets finish
first. T1597 exposes confirmed offline `--reset trust` and `--reset identity` in the
Linux broker; the latter resets both stores. Existing keys never silently rotate. [Validation](artifacts/2026-10-10-t867/README.md)
covers restart, concurrent ownership, bounded invalid input and crash/failure boundaries.

This is storage readiness only: T868 supplies peer trust, T852 composes TLS/pairing,
and T853 owns the production broker lifecycle and directory selection. Windows has
no implementation of this storage adapter yet. Working display/touch remains first
production milestone, followed immediately by webcam, then speakers and microphone.

## T868 authenticated peer-trust persistence

Rust `connection::trust` and Android `ConnectionTrust` now implement bounded saved
approval behind independent storage contracts. Shared canonical records bind exact
peer pins to the local certificate and a nonwrapping revision. Capacity defaults to
64, configurable from 1 to 1024; reducing capacity never silently evicts saved peers.
A remembered approval is written only after the current pairing lease proves TLS
authentication. Revocation invalidates live pairing first; a failed write poisons
reconnect admission. A multi-link broker must revoke all matching pairings in its
single serialized command owner. Saved approval alone never grants media authority.

Linux and Android private-file adapters retain exclusive stable locks. At T868,
interrupted pending/temp state failed closed for explicit repair. T1518 now gives
Android a bounded complete intent: restart validates and publishes that intended
snapshot, never the superseded approval list. Invalid intents remain unchanged
until an explicit offline Reset saved computers. Its durable reset marker precedes
all deletion; interrupted resets finish before any trust load. Reset keeps the
keystore identity and requires a current-view confirmation and exclusive worker
ownership. T1635 implements equivalent complete-intent/reset storage on Linux;
T1597 exposes the confirmed host repair entry and verifies private broker restart. Failure before intent
durability cannot promise persistence, and no failed write reports a successful
revoke. [Original T868 validation](artifacts/2026-10-10-t868/README.md)
includes shared malformed vectors, per-function counters and an actual API 36 tablet
filesystem probe run without installing/restarting the app. T852 still composes these
stores with stock TLS; production presentation and resources remain separate work.

## T852 persisted pairing composition

Both trust policies now expose admission operations that select persisted approval
and complete current authenticated pairing. A saved pin still requires fresh stock
TLS proof. If proof or remembered persistence fails, the matching attempt closes;
a stale callback cannot cancel a newer attempt. Native retirement remains required
before replacement. This reuses existing policy/storage boundaries without adding
a separate broker or UI dependency to the contracts.

[Integration evidence](artifacts/2026-10-10-t852/README.md) demonstrates persisted host
identity reuse through real mutual TLS, restart/reconnect, explicit revoke and wrong
certificate rejection. Android's stock adapter interoperates with Rust while saving
and reopening trust on API 27/34 JVM fixtures. The host broker is implemented under T853. Android service/UI and media
remain T854–T858; no current ADB-free production-display support is claimed.

## T871 local registration boundary

The portable BLRG version-1 registration protocol admits bounded Register,
Unregister, Registered, Status and Rejected packets. Register carries the peer
pin, resource, credential and existing resource profile; it never accepts claimed
ports, paths or process IDs as endpoint authority. Display supplies two listener
capabilities in video/control order; other resources supply one. Local admission
is not authenticated remote media admission.

The Linux adapter uses nonblocking Unix SOCK_SEQPACKET, authenticates both peers
with SO_PEERCRED, and transfers descriptors using SCM_RIGHTS/CLOEXEC. It derives
ports from exclusive TCP listeners bound to 127.0.0.1, rejects shared ports and
other socket types/protocols, and retains capabilities until explicit retirement.
A wrong or still-active route cannot release its listeners. Capture reuses the
same bounded ancillary transport, preserving its existing malformed-packet tests
and allocation-free send path.

[Validation](artifacts/2026-10-10-t871/README.md) covers bounded malformed inputs,
ancillary cleanup, independent callers, ownership and retirement. T872 owns
authenticated media dispatch; T853 owns private runtime directory selection,
election, socket cleanup and the production broker/client lifecycle. No broker
executable or working ADB-free production display is claimed by this boundary.

## T873 asynchronous frame I/O

The Rust transport driver preserves partial frame offsets and absolute active-I/O
deadlines across cancelled waits, services read/write directions independently,
and reborrows existing outbound queue buffers instead of copying them into a
second payload staging buffer. Receive staging is fixed at 64 KiB; deadline
timers are reused. Completed write events follow flush and writer retirement.
Completed receive bodies remain available until explicit consume, and delivery
is rechecked after partial-body revocation.

[Scoped tests/counters](artifacts/2026-10-10-t873/README.md) pass. T872 must compose
these frame events into whole management-record publication barriers and resource
leases, including inbound events arriving while TLS flush remains pending. The
driver alone does not perform admission, native-owner retirement or media routing.

## T872 host resource runtime

The host Session now composes framed I/O, the management decoder and Resources.
Whole-record Commit/Revoke write completions precede the associated transitions.
Media flow validation for a committing generation waits behind that barrier,
while management credit continues; matching early results have one deferred slot
per resource. Invalid/stale protocol events disconnect the link.

Bounded per-channel receive rings and generation-scoped consumer borrow IDs keep
credit charged until actual output completion. Five coalesced readiness slots
avoid notification growth and transport is polled before notifications, preserving
revocation progress during tiny reads. Full resource leases validate callbacks;
local cancellation never substitutes for native retirement. Connection retains
native completion independently and rechecks the current verified pairing.

Production wire session ID is 1 inside each fresh mutually authenticated TLS
stream. Local Pairing epochs are independent on each device and never become
wire session IDs. TLS resumption remains disabled. T853/T854 must agree the
symmetric receive window over authenticated TLS before initial CREDIT and drive
idle `tick` deadlines. Capacity configuration alone is not that agreement.

[Validation and retained regressions](artifacts/2026-10-10-t872/README.md) include
stock TLS duplex admission/control and actual isolated helper exit. The broker
executable/client/bridge composition is implemented under T853; Android service remains pending;
production display/touch remains the next native acceptance milestone.

### T874 private host IPC owner

The Linux broker library now elects one owner using a stable private lock inode
inside an existing owned mode-0700 runtime directory. The directory descriptor
pins socket creation and cleanup across rename. Only an owned stale socket is
removed after election; ordinary shutdown removes only the same socket inode.
The lock file is never unlinked. This does not sandbox hostile same-user code.
Async packet adapters permit one reader and one writer concurrently, retain
borrowed listener descriptors until atomic send, and close received descriptors
on malformed packets. Shutdown revokes I/O; actual descriptor ownership ends
only when the wrapper and outstanding borrows drop. T853 implements explicit private runtime/state paths,
on-demand process startup and registration orchestration.

### T875 authenticated runtime-window agreement

Before either endpoint constructs its production multiplexed Session or sends
CREDIT, the already mutually authenticated TLS stream exchanges exactly 12 bytes
per side: `BLCP`, version byte 1, role byte (host 1, tablet 0), two zero reserved
bytes and a big-endian u32 capacity. Host sends its configured capacity first.
Tablet chooses the smaller of that proposal and its configured capacity and
replies with the selection. Both use that selection in both directions. Valid
capacities are 4096..1048576 bytes. Host rejects a selection exceeding its proposal.
No fallback or implicit equality is permitted. The existing production wire
namespace remains 1 inside each fresh TLS stream.

The host adapter uses one absolute I/O deadline (configured 1 ns..60 seconds,
default five seconds) covering proposal write, flush and complete reply. Error
or cancellation invalidates the setup stream; its owner must drop it, retain
native retirement evidence and recheck the pairing lease before installation.
Remaining queue/quantum/deadline settings stay local. Parsing this record grants
no approval or media authority. T853 invokes this adapter; T854 supplies
the matching Android exchange. Tests use isolated byte streams; production media
and debugging-off acceptance remain T855/T857 and subsequent media items.

### T877 local pairing and discovery control

Authenticated local BLRG v1 IPC adds operation 5 (typed Control command) and
operation 6 (typed Report notice), both carrying zero descriptors. Existing
resource-registration operations and capability validation remain unchanged.
Each control body is at most 128 bytes within the existing 4096-byte packet cap;
request/counter fields are 1..i64::MAX and every extent is exact.

Commands are Inspect, Connect(revision,target), Decide(connection,ticket,allow,
remember), Disconnect(connection,optional ticket), and Revoke(peer). Denial
cannot remember trust. Notice snapshots contain Begin(revision,computer peer),
Device(revision,opaque target,VID,PID,observed accessory), Link(revision,connection,
optional ticket,state,saved trust), Saved(revision,peer), and End(revision).
Pending/approved/authenticated pairing states carry an exact certificate and
local epoch. Discovery has no ticket; closing/quarantined states may precede or
follow certificate discovery. Observed USB IDs never grant authority.

The T853 owner must issue nonrepeating IDs during its lifetime, validate the
current snapshot/selection and exact approval ticket, bound client snapshot
publication and reject stale callbacks. A new IPC connection after broker restart
invalidates cached IDs; clients must not replay commands against a fresh owner.
Snapshot Begin/End revisions must match before presentation uses the result.
These codecs do not themselves approve, connect or revoke anything. T855 consumes
this contract for production presentation using the T853 orchestration boundary.

### T876 read-only Linux discovery

`blent-usb-io --list LIMIT` provides bounded inventory without ADB, device opens,
string queries, interface claims or accessory mode switches. The stock libusb
adapter emits BLUI v2 (T1338): 16-byte header (eight-byte magic, big-endian count u16, six
zero reserved bytes), then 16-byte records (bus, address, port depth, device class,
VID/PID as big-endian u16, seven zero-padded port numbers, final availability byte:
0 available, 1 reserved for USB debugging, 2 configuration unknown). Older
inventory formats are rejected. Availability comes from active interface
descriptors; ff/42/01 reserves the device independently of VID/PID or ADB
authorization. Configuration read failure blocks Connect. The native helper
rechecks the selected handle before mode switches, resets, and interface claims.
Turning debugging off and refreshing inventory releases this mode reservation;
existing broker ownership still requires exact native retirement (T1337).
The maximum is 512 candidates; capacity overflow fails instead of truncating.
Root controllers and hubs are excluded. Other devices have unknown support unless
already reporting the stock accessory VID/PID; this observation grants no trust.
The Rust Scan adapter bounds bytes/time and retains independent native Completion.
T853 maps this native data to opaque IDs and uses the T879 selected-device metadata gate before any accessory switch.

### T878 local endpoint pumping

A portable Endpoint boundary carries exact resource lease/channel identity,
current authority, outbound allocation capacity and consumer borrow/completion
operations. Session implements it. The host Pump owns one local byte-stream
handle and bounded state for both directions; it never spawns per-block tasks.
Configured producer blocks are capped to the endpoint's retained-allocation
capacity. One pending consumer borrow holds credit until complete write/flush.
Independent active-I/O deadlines do not charge idle socket reads. Errors poison
only this pump. The owner must still cancel the whole affected resource, retire
all its channel handles and observe any independent native worker Completion.

The T853 reactor must poll pumps after local socket readiness AND Session progress
(including freed queue capacity), and continue polling Session while consumers
stall. It must schedule idle resource ticks. A constructor, buffer drop, cancelled
wait or kill request cannot establish native resource retirement. These library
boundaries are tested but do not themselves enable production media without ADB.

## T853 on-demand Linux broker composition

`blent-usb-broker` now composes the discovery, private local IPC, persisted
identity/trust, stock mutual TLS, receive-window negotiation and bounded resource
bridges. Build locally with `cargo build --offline --locked -p blent --features
accessory-transport --bin blent-usb-broker`. Launch requires absolute `--runtime`,
`--state` and `--helper` paths. Runtime/state directories must be private and owned
by the user; the broker creates missing directories with mode 0700. The helper
must be the locally built `blent-usb-io` executable. No helper is downloaded,
installed or selected from peer input. Packaging remains deferred under T861.

The client `linux::client::Connector` starts the executable on demand and shares
one elected owner across callers. Caller loss revokes only that caller's routes;
it does not terminate the shared USB connection or other callers. Discovery runs
without switching device mode. A current explicit Connect selects an opaque
inventory target; the native helper rechecks its observed address/VID/PID before
switching. Only current approval plus fresh TLS proof grants media authority.

The portable Controller owns tickets and lifecycle policy. A separate bounded
native worker exclusively owns trust storage, so blocked persistence cannot stall
existing media. Revocation immediately closes matching live links, and its IPC
completion waits for durable deletion. Saved notices continue reflecting durable
storage until that operation succeeds. Each link has its own asynchronous owner
and native helper admission. Cancellation does not release native capacity; task
completion and actual helper completion are independent retirement conditions.

Only authenticated local registrations can provide loopback listener descriptors.
Connections to those listeners begin after the corresponding resource becomes
current. Display uses ordered video/control listeners; camera, microphone and
speakers each use one. Bounded pumps continue independently when another local
endpoint stalls. Sockets close before route capability retirement. The broker's
control IPC carries metadata and descriptors, never media payloads.

Capacity options and defaults are: `--clients 16`, `--links 4`, `--devices 64`,
`--registrations 64`, `--trust-peers 64`, `--block-bytes 65536`,
`--channel-bytes 262144`, `--queued-messages 64`, and `--quantum 65536`.
Higher limits permit more concurrent work and retained memory. Receive windows
are negotiated to the smaller peer limit; producer blocks respect that window.

Trust-worker admission is process-owned across broker startup attempts (T1100).
`BLENT_USB_AUTHORITY_WORKERS` selects 1–4096 active/retiring authority threads,
default 1, and is read once when the process initializes its admission context.
The usual single broker per process shares that worker across its links. Higher
values permit independent broker instances in one process and retain more thread
and storage resources; they do not release an old admission early. Correct an
initialization/configuration error before restarting the process; a cached failed
context is not silently replaced. Admission precedes filesystem/socket effects,
and cancellation or logical worker loss retains the original slot until actual
thread exit, destruction and join. Original identity-store ownership follows published key views, TLS configurations
and independently selected signers through their actual consumer lifetime (T1102).
Queued or cancelled links cannot unlock that store while their original identity
consumer remains. The guard is an acyclic resource owner; logical task completion
or a timeout alone is not evidence that native consumers have retired.
Deadline defaults are `--io-timeout-ms 5000`, `--setup-ms 60000`,
`--approval-ms 120000`, `--resource-timeout-ms 120000`, `--tls-timeout-ms 10000`,
and `--retirement-timeout-ms 5000`. Resource admission and approval accept
1–600000 ms; TLS and retirement observation accept 1–60000 ms. TLS configuration
is validated before native startup and retained by each original link snapshot.
Human READY coordination uses the approval budget before the separate TLS budget
starts; window exchange keeps the selected I/O budget. The controller retains its
original absolute setup/approval deadline. Longer TLS budgets tolerate slower
peers; shorter budgets reject stalled setup sooner without proving native retirement.
Inventory refresh is two seconds with one five-second native scan at a time.
Failed scans explicitly report unavailable inventory. SIGINT/SIGTERM stop new
work and observe retirement using the selected budget (five seconds by default).
Expiry reports unresolved cleanup; it does not release original native admissions
or identity consumers. Longer budgets wait longer; shorter budgets return cleanup
failure sooner, without changing the evidence required for safe replacement.
Resource admission settings belong to each original link snapshot. Expiring one
pending resource preserves unrelated admitted media and never proves native
retirement. A longer admission timeout retains pending consent/preparation longer;
a shorter timeout rejects slow admission sooner.

Permanent isolated tests exercise the executable, owner election, client loss,
identity restart, real mutual TLS, durable trust/revoke, descriptor-only routing,
duplex control bytes and stuck native shutdown. These tests do not establish
debugging-off production media acceptance: pairing qualification T855 and display/touch T857 remain
required alongside T846; Android service T854 is implemented. Linux is the implemented broker backend;
Windows runtime support is unavailable, and macOS remains declined.

</details>

<details>
<summary>Android transport, private worker and setup reference</summary>


## T881 Android transport ownership

Android now implements the same BLCP v1 receive-window contract as the host.
`ConnectionWindowNegotiation` consumes only the 12-byte proposal, selects the
smaller valid capacity, and publishes it only after the whole reply and its
flush complete. Exact opaque receipts reject stale callbacks. A single absolute
deadline spans proposal, reply and flush; byte progress does not extend it.

`ConnectionFrameReader` and `ConnectionFrameWriter` are separate portable state
owners. Native adapters receive exact borrowed array ranges and return them only
after the original operation finishes. T1759 groups up to two write slices plus
flush into one bounded transaction (at most 40 + 65,536 bytes); a full successful
completion acknowledges flush, while a shorter result acknowledges only its
written prefix. T1758 local-stream writes use that same transaction with one borrowed
slice and no gathering. Header/body offsets
survive short reads/writes and zero progress. The reader has a fixed 64 KiB body
buffer; the writer retains the caller-owned payload until final flush. Its
next-connection write policy can gather payloads up to 16 KiB with their header
in a reusable limit + 40-byte scratch array; zero disables gathering, and larger
frames borrow the original arrays. Native completions cannot authorize scratch
reuse before the original write/flush finishes. A completed receive frame has one consumer claim, remains retained until
release and cannot be retrieved after cancellation. Cancellation prevents reuse
but keeps outstanding native loans visible until their exact completion.

Active frame deadlines span the complete header/body and, for writes, flush.
An idle reader has no active-frame deadline. A supervisor must tick deadlines
while native calls block and retain process/worker ownership through actual
retirement; these pure state machines do not interrupt syscalls or establish
native worker exit. Authenticated identity, media consent, resource leases and
receive-credit release remain the session owner's responsibilities.

[Evidence](artifacts/2026-10-10-t881/README.md) covers permanent cancelled/duplicate
loan and frame-claim regressions, fragmented/coalesced frames, exact extents,
bounded mutation, deadlines and independent directions. Actual maintained Rust
and Android TLS adapters exchange BLCP plus management CREDIT/DATA using the new
framing on API 27/34 JVM fixtures. Production resource dispatch is T882; native
service ownership is T854. JVM interoperability does not satisfy physical-device
acceptance or the API 27/28 native-provider gap T863.

## T882 Android resource-session boundary

`ConnectionTicket`, `ConnectionApproval` and `ConnectionResourceLease` are now
independent contract values. Pairing, persisted trust and resource policy use
those values without exposing their implementation classes in session/endpoint
signatures. Constructing a value still supplies no authentication proof.

The portable `ConnectionSession` contract is implemented by `TabletSession`.
Its single serialized owner composes management decoding, resource policy and
multiplexing after authenticated pairing and the completed BLCP window agreement.
Only the trusted native adapter may supply that authenticated ticket. Offer
publication reports a validated profile and owned credential; permission wait,
preparation and host Commit remain distinct transitions. Media authority begins
only after Commit admission. Declined or timed-out resources close independently;
a late Commit installs a draining generation without granting DATA credit.

Display owns video and control together. Camera, microphone and speakers have
independent lanes. Five lazily allocated receive rings each use the agreed window;
a contiguous consumer read borrows existing storage rather than copying it.
Credit returns only after the exact consumer receipt completes. Outbound array
admission transfers ownership to the session; the caller must not mutate or reuse
an accepted array. Queue byte/message limits provide backpressure independently
of inbound credit. Self-aliased ring pushes are rejected before any mutation.

Management output has 16 bounded publication slots, with one complete record
admitted to the mux at a time. A Revoke ACK takes effect only after every fragment
and the actual writer completion. One replacement Offer may wait behind that
barrier: the host can receive the ACK before the tablet's flush callback runs.
Channel generation replacement also requires peer terminal, writer and local
consumer retirement. Disconnect revokes authority immediately but does not free
native loans; transport exit and each local endpoint's actual retirement remain
separate, explicit evidence. Failed exact writer completions poison the session;
foreign or duplicate completion receipts fail before changing ownership.

Normal state-event admission stops at 28 events. Eight reserved cleanup positions
permit Closing and Retired for every resource even if the event consumer stalls;
the hard bound is 36. Readable notifications instead coalesce in five fixed slots
and rotate across channels. Resource scans iterate the fixed four-slot array,
without allocating a temporary collection per received/written frame.

Capacity defaults are a 256 KiB window, 64 queued messages per lane, 64 KiB
scheduling quantum and 120-second resource setup timeout. Supported ranges are
4 KiB–1 MiB, 1–1024 messages, 1–65536 bytes and 1–600000 milliseconds respectively.
Larger windows retain more bytes when consumers stall; smaller quanta increase
scheduling/framing work. These are bounded configuration choices, not throughput
claims. No new performance timings or physical-device acceptance are implied.

T854 supplies native accessory/service ownership and process-death quarantine.
Locally allocated listeners remain T857; Binder presentation remains T855. Production media adoption and
actual debugging-off acceptance remain T855/T857–T860. The portable session alone
does not enable the production application's ADB-free connection.

## T883 bounded Android native session runner

`ConnectionEndpoints` separates resource commands and buffer loans from the
framed protocol interface. `ConnectionRun` exposes that endpoint interface plus
transport progress, failure, stop and retirement state. `ConnectionIo` defines
exact native requests/completions independently of stock streams or Android
services. The protocol owner and its native adapter remain separate modules.

`ConnectionSessionRunner` serializes framing and session progress. One read and
one write/flush may be outstanding; each completion names its exact request.
Partial/zero progress preserves the active frame's absolute deadline. Invalid
counts, malformed frames, foreign callbacks and native failures stop protocol
admission. Completed writes reach session publication only after actual flush
completion. The owner handles at most two native completions per advance.

`StreamConnectionIo` owns three reusable daemon workers: read, write/flush and
close. Each direction retains one bounded slot through completion consumption;
there is no executor queue or new thread per chunk. Native close never runs on
the protocol owner. A blocked direction cannot stop the sibling or supervisor
clock. The optional concurrent `ready` callback is an enqueue-only wake hint;
it must not invoke the serialized reactor directly and may run during startup.
A bounded conflated wake plus an independent timer avoids adding timer latency
to every header/body/flush and still observes blocked operations.

Cancellation immediately revokes session authority and native admission. Exact
callbacks after cancellation retire ownership without delivering media. A final
callback racing actual native exit cannot restart protocol processing or falsely
fail a clean stop. Interrupted idle workers fail closed instead of silently losing
a direction. Partial worker-start failures remain observable and owned; inability
to start the closer leaves an explicitly unretired owner.

The default active-frame timeout and cleanup deadline are each five seconds,
configurable from 1–60000 milliseconds. Cleanup timeout sets a process-termination
request; it never marks native I/O retired. Retirement requires actual read,
write and close worker exits. A close failure also requests process termination,
even after the calls have exited. The containing service must retain physical
admission until actual process death; this runner cannot establish OS handle
release, local endpoint exit, or Binder death on its own.

Private process/IPC supervision is implemented under T884; T854 now composes
USB discovery/permission, identity/trust and TLS setup with that service.
Locally allocated endpoint pumps and debugging-off display acceptance remain
T857. Physical native-stream acceptance is not established by portable or JVM
tests.


## T884 private Android connection process and control boundary

`ConnectionWorker` defines lifecycle and bounded command admission independently
of Android Binder, USB, TLS and storage. Typed configuration, pairing decisions,
trust updates and connection events use a flat versioned codec. Encoded metadata
is limited to 4 KiB; the complete Parcel is limited to 8 KiB. Strict generation,
boolean, string, opcode and trailing-data checks reject malformed envelopes.
Neither contract nor codec transports media buffers.

`ConnectionWorkerService` runs in the nonexported same-UID `:connection` process.
It accepts one generation and one START for its lifetime. Same-UID one-way Binder
calls only validate and admit bounded control work; worker construction, native
execution, event delivery and cleanup run outside Binder callbacks. Commands and
events each have 32 slots. Callback loss, overflow or rejected delivery requests
process exit. A failed callback death-link exits before native factory admission.
Main-process death, explicit EXIT, unbinding and service destruction also request
exit; no new native owner can replace a stalled one within the same service.

`AndroidConnectionWorkerRun` owns binding and outgoing calls independently of
its caller's coroutine. START is treated as potentially effective before its
transaction returns. STOP and EXIT have separate asynchronous admissions so a
blocked STOP cannot prevent EXIT. Ended and framework binding invalidation are
execution observations, never substitutes for actual Binder death. Failed
retirement retains the binding and outstanding calls; replacement remains
quarantined until process death and actual local call completion. Generations
fail on exhaustion instead of wrapping. A late Binder still receives STOP/EXIT
while ownership is retained. Retirement without a Binder atomically closes
callback admission before unbinding. Failed death-link registration revokes
START admission before releasing the waiting sender.

These are process/control adapters. T854 now supplies the production factory for
USB selection, permission, identity/trust, approval and TLS setup. T855 supplies presentation, and T857 supplies local media
endpoints and production display/touch acceptance. Robolectric lifecycle fixtures
are permanent automated regressions, not proof of physical USB or kernel Binder
termination behavior. No ADB-free production-media support is claimed here.

Validation: [T884 retained evidence](artifacts/2026-10-10-t884/README.md):
265 connection tests, 85 per-function coverage checks, 116 executable JVM method
counters above 80%, and 134 complexity checks at or below 7.


## T886 authenticated Android setup owner

`ConnectionSetup` is a prompt serialized control boundary; `ConnectionSetupBackend`
and `ConnectionSetupLifetime` define blocking native operations independently of
Android, sockets, USB discovery or storage implementation. `ConnectionSetupOwner`
uses one authority worker for exact pairing/trust mutations and a separate native
closer. A bounded control gate immediately invalidates admission on stop or matching
revocation even while TLS or durable trust publication is blocked. The containing
reactor must supply concurrent wake hints and an independent `advance()` timer.

Setup exchanges bounded public certificates, coordinates current approval with
READY, verifies stock mutual TLS, durably records explicit remember consent and
negotiates the authenticated BLCP receive window. It never treats HELLO, a USB
metadata match or permission approval as peer identity proof. A queued revoke
arriving before the peer is discovered prevents that peer's later admission.

`ConnectionSetupReady` lends its framed I/O handle, approval and selected capacity;
the setup owner retains ownership. Consumers must check `current(approval)` before
dispatch and disconnect immediately after revocation. `TabletSession` has no
injected approval callback; T854 composes approval through its connection owner. Successful
remember writes emit a durable Trust(true) fact even if cancellation prevents
admission; a subsequent revoke emits Trust(false) only after its deletion succeeds.
Cancellation alone does not undo previously granted remember consent.

`SocketConnectionSetup` composes existing HELLO/READY/TLS/window implementations.
Absolute read deadlines cover fragmented discovery/readiness/window records; the
independent supervisor also bounds blocked native writes, TLS and close. READY
uses the remaining consent deadline; TLS is bounded by both that deadline and
its native-operation budget. Late native completions cannot reset expired phase
deadlines before the next reactor tick. Even unrelated remembered-peer deletion
is bounded after setup is ready. Retirement grace begins at actual stop time. Strict
certificate parsing precedes approval presentation. Late TLS wrappers remain
owned and close when cancellation already began. The single close admission is
shared with framed I/O; failed socket/bridge close cannot establish retirement.
Actual native setup and I/O worker exits remain part of aggregate owner retirement.

The standalone setup contract defaults to 10 seconds for each native phase,
120 seconds for approval, 2 seconds for retirement and 64 remembered peers. Supported deadline ranges are
1–60000 ms for native/retirement phases and 1–600000 ms for approval; trust capacity
is 1–1024 peers. Larger capacities retain more trust state; longer deadlines delay
failure recovery. These are configuration contracts, not measured performance gains.
T854 exposes them through production worker configuration, using its single shared
5-second retirement default for setup and the session runner. The selected channel
window remains bounded by both peers' configured limits.

Accessory selection/permission/opening is implemented under T887, supervised by
T889 and composed by T854. Pairing UI and physical debugging-off acceptance remain T855,
and actual display/touch routing and acceptance remain T857. Loopback tests do not
establish native AndroidKeyStore, physical USB or real Binder-kill acceptance.

Validation: [T886 retained evidence](artifacts/2026-10-10-t886/README.md):
312 ordinary connection tests and 12 Rust/Android TLS interoperability tests pass;
61 individual source-function checks and 80 executable JVM method counters pass
(minimum 88.89%); 208 reviewed functions have cyclomatic complexity at most 9.

## T887 Android accessory selection and native opening

`AccessoryDescription`, `AccessorySelection`, `AccessoryResolver` and
`AccessorySelectionOwner` keep selection policy independent of Android and native
I/O. Length-prefixed SHA-256 snapshots preserve null versus empty metadata and
reject malformed Unicode and fields larger than 512 UTF-8 bytes. A positive,
nonwrapping epoch plus the snapshot digest forms the canonical worker device
token. Replacement invalidates the previous selection before attempting a new
scan. Stale callbacks cannot invalidate a newer selection. Snapshots default to
32 accessories, with a configurable range of 1–1024; bounds are checked before
traversal. T854 forwards the chosen capacity through composition.

`AndroidAccessoryInventory` re-enumerates an exact, unique supported candidate and
checks actual `UsbManager` permission. Its selection snapshot consistently omits
serial: Android 29+ can require accessory permission to read that field, so using
it before consent prevents permission requests and using it only afterward changes
the selection token. Otherwise identical public metadata is ambiguous even when
serials differ; no unique physical identity is claimed. Native metadata never
grants pairing or media authority. The supported manufacturer/model/version
profile is injected; T854 coordinates the production profile with the host helper.

`AndroidAccessoryPermission` owns one permission request and its native cleanup.
Callbacks use a private action, an immutable package-directed PendingIntent and
an app-signature permission gate on API 27/34; API33+ additionally registers a
nonexported receiver. Extras claiming permission are ignored. The receiver only
correlates a current request and admits one background hint. Queue rejection
changes local failure state; it does not perform native cancellation on the
receiver thread. A supervisor must observe `failure()` independently of native
progress. A fresh snapshot and real permission check precede result delivery,
and the main serialized owner must call `confirm` before admitting a worker.

Monotonically increasing request epochs and exact pending receipts reject stale
replacement/completion. Failed cancellation retains the native token for cleanup.
A blocked previous cancellation prevents creation of a replacement token. Late
registration after close is unregistered by its retained native operation.
`retired()` includes actual operation completion, successful unregistration and
release of every pending token; a stop request or reported result is insufficient.

`AndroidAccessoryOpening` owns descriptor acquisition, independent stream wrappers
and the socket bridge. It retains every current native owner before advancing,
checks selection/permission before and after opening, and rejects late/stale
results. Cancellation races close late acquisitions; failed native cleanup cannot
establish retirement. The caller must retain the opening owner even when `open`
throws and must supply its current-selection gate. Native opening and close belong
on supervised workers, with independent timeout/process-retirement enforcement.

These are tested components, not accepted production USB support. T854 composes them
with the private connection service, setup owner and reactor, including permission
failure monitoring, detach invalidation, current-selection/current-approval gates
and actual retirement. T855 supplies pairing presentation and physical acceptance;
T857 supplies production display/touch. Physical detach/reattach remains T855/T862.

Validation: [T887 retained evidence](artifacts/2026-10-10-t887/README.md):
361 connection tests pass without skips; all 47 inventoried production functions
and 78 executable JVM methods pass individual line coverage (100% for these
methods). All 89 reviewed functions have cyclomatic complexity at most 7.

## T888 authenticated runtime supervision

`ConnectionRuntime` and its prompt `ConnectionRunFactory` separate supervision
from Android, sockets and native construction. `ConnectionRuntimeOwner` retains
setup and one returned runner. Its injected monotonic clock bounds dispatch;
invalid/backward/exhausted time closes admission using the last valid cleanup
time. A factory is attempted once. A throwing construction or failed stop keeps
ownership quarantined because partial native effects cannot be ruled out.

A stable `ConnectionEndpoints` facade checks current approval and the retained
connection ticket before new work. `prepared` and `permissionRequired` reject
future/negative timestamps and use the supervisor’s monotonic time. During a
serialized local dispatch all endpoint operations share that turn’s time sample.
Approval loss denies new work immediately. The supervisor stops the runner after
the local operation returns. Read/offer/current deny admission after revocation; reject also requires an
active session. Exact consumed receipts and native-retirement evidence remain
valid cleanup after stop, with the same connection/lease validation. Cancel can
reach an already-closing retained lease. This preserves `TabletSession`'s existing
post-revocation borrowed-buffer contract without reopening transport authority.

Event delivery is bounded. Stale Offered, Readable and ADMITTED events are filtered;
Closing and Retired events remain available only for the retained connection.
Durable trust facts survive logical cancellation. Clean setup/runner termination
also initiates aggregate cleanup even without a failure. Ended is a request to
finish ownership, never evidence that native calls or the OS process exited.
Actual retirement requires setup and runner completion; external endpoint workers
and private-process death remain separate owners in T854/T857.

T854 implements the production service/native factory, configuration and USB
metadata wiring. Pairing/connection presentation remains T855 and real production media
remains T857–T860. The runtime factory must be prompt and retain partial native
ownership on failure; native I/O, identity loading and trust storage do not belong
inside synchronous runtime construction.

Validation: [T888 retained evidence](artifacts/2026-10-10-t888/README.md):
382 ordinary connection tests and 14 real Rust/Android TLS interoperability tests
pass. All 32 inventoried production functions and 34 executable JVM methods pass
individual line coverage (100% for these methods); 129 reviewed functions have
cyclomatic complexity at most 9.


## T889 permission supervision and T890 shutdown budgets

`AccessoryAdmission` separates the main-process permission supervisor from native
Android APIs. `AccessoryAdmissionOwner` owns one native worker, an independent
closer and a 32-slot callback queue. `AndroidAccessoryAdmissionBackend` owns the
actual detach receiver, inventory and `AndroidAccessoryPermission`. Construction
is inert. The control owner supplies an independent timer; callbacks only enqueue
bounded work or synchronously invalidate selection. USB metadata and permission
never substitute for TLS proof or media consent.

Native request/callback deadlines are separate from the absolute human consent
window. Duplicate/stale permission results cannot publish a second admission.
Stopped late startup cannot begin enumeration. Failed native cleanup, partially
constructed owners and still-running threads retain ownership; cancellation is
not retirement. T854 connects these owners to worker binding, and T855 supplies
presentation and native debugging-off acceptance.

`AndroidConnectionWorkerRun` now derives its default shutdown grace from configured
native retirement plus 1000 ms (maximum supported reactor cadence), then permits
5000 ms for process exit and local cleanup. Existing explicit timing overrides
retain their bounds. A correctly tagged Ended permits prompt EXIT even after STOP;
actual Binder death and finished local calls remain mandatory before retirement.

[T889 evidence](artifacts/2026-10-10-t889/README.md): 45 tests, 48 inventoried
functions and 52 executable JVM methods passing individual coverage (100% line),
103 reviewed functions at cyclomatic complexity <=9. [T890 evidence](artifacts/2026-10-10-t890/README.md):
42 tests, 35 inventoried functions and 40 executable JVM methods passing individual
coverage (100% line), 44 reviewed functions at complexity <=9. These measurements
are scoped framework-model results, not native USB/Binder acceptance.


## T854 production Android composition

`androidUsbConnection` is the main-process entry point. `ConnectionAdmissionRun`
retains T889 permission admission throughout one T890 private-process client.
Native permission must complete before binding; caller-supplied device text cannot
bypass selection. Detach invalidates selection immediately and wakes cancellation.
A separate timer observes admission failure while the child connection is waiting.
Late pairing/status callbacks cannot present stale authority; durable trust facts
remain observable. Both actual permission retirement and actual worker/Binder
retirement are required before replacement. A stuck child does not block the
independent cleanup deadline; unconfirmed ownership stays quarantined.

`ConnectionWorkerService.createWorker` uses `AndroidConnectionFactory`.
Construction captures suppliers only. `AndroidConnectionSetupBackend` opens USB
and the retained socket bridge on the setup authority thread, then loads the
AndroidKeyStore identity and app-private trust storage. Native work, including
late factory results, remains owned through cancellation. Existing identity/trust
identity files are preserved; an invalid directory fails explicitly. T1518 resumes
validated complete trust intents and confirmed resets. Invalid trust intent bytes
remain untouched until explicit reset; no automatic key rotation occurs.

`AndroidConnectionWorker` serializes bounded commands and events with a conflated
wake channel and independent timer. It composes T886 authenticated setup with T888
runtime and T883 session I/O. It advertises zero media capabilities until T857
supplies real endpoint owners. Internal Ended does not imply native retirement;
the containing service reports execution completion after cleanup. Media bytes
never travel through Binder.

Configuration is carried in private same-APK spec schema version 2; command/event
schemas remain version 1. Limits are validated before native work:

| Option | Default | Supported range | Tradeoff |
| --- | --- | --- | --- |
| Native setup/permission operation timeout | 10000 ms | 1–60000 ms | Longer waits tolerate slower native calls but delay recovery |
| Human permission/pairing approval | 120000 ms | 1–600000 ms | Absolute consent window; native calls keep their shorter budget |
| Native retirement | 5000 ms | 1–60000 ms | Shared by setup and session cleanup; longer grace delays quarantine |
| Accessory snapshot capacity | 32 | 1–1024 | Bounds lookup work and retained metadata |
| Remembered peer capacity | 64 | 1–1024 | Bounds trust state; lowering below saved usage fails without deletion |
| Reactor timer cadence | 10 ms | 1–1000 ms | Longer cadence lowers idle wake frequency but delays deadline observation |

Existing per-lane byte/message, scheduling quantum, I/O and resource setup limits
are forwarded unchanged. T890 derives outer process shutdown allowances from the
same native retirement budget. Each main-owner cleanup or reactor-completion wait
allows that budget plus 6000 ms. These are configurable bounds, not measured throughput claims.

The selected-device production host helper now advertises manufacturer/model
`Blent`/`Blent`, version `1`, matching Android's accessory filter. The explicit
prototype helper path keeps its separate `Blent USB Probe` profile. Neither
profile grants authentication. Android's manifest opens MainActivity on accessory
attachment; T893 now connects Android UI/presentation and activity lifecycle to the new
entry point. Real display/touch, camera and audio remain T857–T860. No ADB-free
production-media support or physical-device acceptance is claimed by composition.

Validation and exact source/counter evidence are retained under
[T854 artifacts](artifacts/2026-10-10-t854/README.md). Synthetic KeyStore provider
tests exercise the loader boundary and signatures only; native AndroidKeyStore
isolation, physical USB and actual Binder-kill acceptance remain T855/T846.

</details>

<details>
<summary>Pairing presentation and display ownership milestones</summary>


## T892/T893 production Android pairing presentation

MainActivity now retains the application-owned `ConnectionBinding` through
`ConnectionOwner`, which captures only application context. Recreating, stopping
or destroying an Activity does not forget a still-owned USB connection. Android
hides the approval dialog while the Activity is stopped and presents the same
current choice when it resumes. Explicit Disconnect/Revoke retires the link;
individual media owners keep their own foreground/background consent policies.
Actual process death remains the containing native ownership boundary.

USB accessory intents start fresh selection/permission admission when no attempt
is active; they never consume token extras or reapply legacy ADB credentials.
Duplicate attachment intents do not replace an active attempt. Ordinary launcher
and token-delivery intents retain the existing ADB path. The settings sheet has a
separate USB section, and an approval dialog appears without opening settings.
It compares Computer with Computer and Tablet with Tablet across devices, resets
Remember for each exact displayed choice, and treats denial/dismissal explicitly.
The dialog scrolls on short windows. Camera/microphone permission stays separate.

T895 publishes restored peer metadata without prompting or granting TLS proof;
T896 publishes authenticated status only after verified proof, durable trust,
negotiation and I/O installation. Current-peer revoke waits for a durable trust
result. Disconnected saved-computer management is follow-up T897; user-editable
connection capacities/deadlines remain T898. The UI currently uses validated
T854 defaults. Production display/touch/audio/camera routing remains T857–T860.

[T893 evidence](artifacts/2026-10-10-t893/README.md): 711 offline connection/UI
regressions pass on applicable JVM/API 27/34 fixtures. All 139 scoped inventory
functions and 162 executable JVM methods meet individual 80% line coverage;
41 production complexity entries are at most 9. Physical production pairing,
revocation and AndroidKeyStore/accessory behavior remain T855/T846; none is
inferred from Robolectric, and no installed app was replaced for these checks.

## T894 production host pairing controls

The GUI now has a USB connection tab backed by T900 immutable snapshots and the
T901 Linux native client. T903 associates each queued command with an exact,
retained outcome. Device connection, corresponding Computer/Tablet fingerprint
comparison, explicit approve/deny/remember, disconnect and saved-peer revocation
are available. Stale tickets and reconnect lifetimes cannot replay choices;
background refresh cannot confirm a queued mutation. Retry waits for actual
client/native retirement, and terminal status with incomplete cleanup is visible.

Local acceptance uses sibling broker/helper binaries and private runtime/state
roots, resolved by the Linux adapter. Packaging remains deferred T861; Windows
ADB-free USB remains unsupported T902. Existing media/control protocols are not
yet routed over the connection. T855 retains joined production-device pairing
acceptance, followed by display/touch T857, camera T858 and audio T860/T859.

[T894 evidence](artifacts/2026-10-10-t894/README.md) retains 98 passing GUI unit
tests plus actual isolated GUI startup, native per-function counters for all new
functions and changed App wiring, stale-action/lifecycle widget tests and the two
draft fail-before-fix regressions. No device support is inferred from those tests.

## T905/T906 Android local channel ownership

The connection worker now composes the protocol runner with a bounded local
resource controller. Display owns control and video listeners as one exact lease.
Both listeners bind IPv4 loopback with OS-allocated, distinct ports before
Prepared; an invitation becomes visible only after current protocol admission.
No wire field selects an address or port. Other resources still require their
separate permission and native adapters and cannot acquire listeners here.
At T906 the capability mask stayed zero pending Activity composition. T907 now
advertises display and binds its routes on Android. Host integration remains T908;
joined production USB display acceptance remains T857.

Native bind, accept and close run on retained workers. Each channel has at most
one outstanding read and one write/flush, and one bounded producer block. Block
size is capped by the negotiated window and 64 KiB. Consumer writes borrow ring
storage until exact write/flush completion; the resource cannot return ownership
while a pump or native endpoint remains live. An idle accept begins its startup
deadline only on admission. Bind and active I/O deadlines remain absolute.

The controller drains at most 32 endpoint events per turn and scans four resource
slots. A failed channel cancels its resource and its sibling display channel;
resource quarantine does not terminate an otherwise live connection. Whole-link
shutdown requires every native owner to retire or the containing process to exit.
Partial construction, failed close and late failed stop retain uncertain ownership;
a timeout alone never grants a replacement. The worker's existing independent
10 ms default timer drives progress even without native wakeups.

[T906 evidence](artifacts/2026-10-10-t906/README.md) includes real JVM loopback
listeners and protocol/mux/pump traffic in both directions, bounded invalid-port
and lease-counter cases, late-construction/cancellation regressions, stale leases,
partial factory failure, sibling cleanup and per-method native counters. These
fixtures do not establish physical USB, Android Binder/Activity lifecycle or
rendered-frame/input acceptance. T855's production tablet pairing trial is deferred
by the owner's 2026-10-10 test-later decision; implementation continues locally.

## T909 private display lease publication

The worker now obtains routes through a runtime snapshot guarded by current
pairing approval, matching connection ticket and exact resource admission. Setup
metadata cannot publish media events. Private same-UID IPC carries a bounded
route and its exact closure, reusing the existing 4096-byte envelope and bounded
queues. Media payload remains in the connection process.

Presentation checks the worker-generation reference, authenticated peer ticket
and local resource-owner sequence. Equal counters from another process cannot
replay a route, and a late closure cannot clear a replacement. Whole-connection
admission cancellation publishes exact route revocation before native cleanup
waits. Native ownership and logical UI authority remain separate.

[Evidence](artifacts/2026-10-10-t909/README.md): 617 passing offline tests; all 157
scoped functions and 231 executable JVM methods meet individual 80% line coverage;
261 reviewed production/test functions have cyclomatic complexity at most 9.
T907 supplies Activity/session binding and enables Android display advertisement.
Physical pairing and joined display/input acceptance remain
T855/T857 and were not run during this implementation.

## T907 Android Activity display routing

Android now advertises display capability only. A private route reaches the
Activity adapter only with active authenticated presentation and a matching peer
ticket. The adapter translates it to the independent `DisplayEndpoint` contract;
`SessionCoordinator` owns route revisions and applies control/video together.
A route change invalidates both old destinations and pending control callbacks
before installing new credentials and locally allocated ports. Video waits for
the new control greeting's mode/codec. Installation failure clears both routes
and reports an error; revision exhaustion cannot wrap into old authority.

An explicit active USB selection with no admitted display clears the Activity's
old destination. Stopping an Activity cancels its route observation and stops
control/video while preserving the application-owned connection and independent
camera/audio owners. Resuming checks the latest route before reconnecting;
recreation creates fresh Activity bindings against the retained connection.
Automatic accessory requests require a current native accessory and an unused
process-owned attachment epoch. Android's protected detach broadcast renews the
epoch; Activity actions and supplied accessory extras do not. The same attachment
cannot undo Disconnect/Deny/Revoke, including after Activity recreation. Manual
Connect remains available. Missing detach evidence rejects automatic admission.
A revoked route cannot be restored by background resume or persisted ADB
credentials. The DUMP-protected token boundary publishes a monotonic delivery
revision with each accepted token, including unchanged tokens. Only a delivery
after the latest USB selection/revocation can select ADB; launcher events cannot
create that authority. Delivery while stopped is consumed on resume. It cannot
replace an available USB display, and delivery revision exhaustion rejects delivery. A newly opened Activity with no active
USB selection retains ordinary ADB startup. USB credentials never enter the
legacy preference store. Route revisions span backend changes within a session.

[Scoped validation](artifacts/2026-10-10-t907/README.md) retains API 27/34 lifecycle,
Activity recreation, private route/credential boundaries, stale callbacks, partial
installation and bounded invalid-input regressions. Host registration/reconnection
still belongs to T908. Real rendered frames and touch/mouse require T857; the
owner-deferred tablet pairing trial remains T855. Nothing was installed or reloaded
for this implementation.

## T910 portable host registration client

One client model owns one resource registration exchange per local IPC lifetime.
Request IDs 1 and 2 correlate registration and cancellation; broker-issued route
owner/revision counters disambiguate delayed statuses. Only exact current-route
Active can admit media. Closing or failure immediately revokes admission and cannot
be undone by a late Active response. Register exposure is recorded before native
I/O, so an interrupted operation cannot silently free uncertain remote ownership.

Pre-exposure cancellation and pre-ownership rejection prove no remote resource;
otherwise explicit Retired is required. Failed status, IPC loss, deadlines and
native worker exit alone do not prove broker endpoint retirement. The independent
Client contract also requires actual native worker retirement before releasing its
capacity. Native descriptors remain outside the portable model. T911 supplies the
Linux adapter; T912 provides retained session listeners before T908 integration.
[Validation](artifacts/2026-10-10-t910/README.md) covers bounded transitions and
invalid inputs with native per-function counters. No physical acceptance claimed.

## T911 retained Linux registration adapter

The process-owned factory uses authenticated local packet IPC, configurable
capacity (default 16, range 1–256), startup (10 s), admission (30 s) and cleanup
(5 s) deadlines. Deadlines must be positive and at most 60 s. More capacity retains
more workers/listeners; longer deadlines tolerate slower work while retaining its
resources. User-facing controls remain T898.

Each resource has one retained native thread and IPC lifetime. Exclusive IPv4
loopback listeners are validated using the existing adapter, sent atomically and
retained independently of caller handles. Logical close immediately revokes
admission and wakes Unregister; the IPC cleanup path stays open for exact broker
proof. Repeated close or malformed replies cannot extend cleanup deadlines.
Active idle routes have no arbitrary media-read deadline.

Capacity releases only after remote retirement, proof of no registration, or
proven exit of the original broker process, AND actual local native thread/runtime
retirement. T1007 binds a kernel process-lifetime observer from the authenticated
original socket before any registration exposure. The independently retained
observer survives IPC timeout, failure and panic; it cannot refer to a later
broker or a reused PID. Lost IPC while that process is alive retains ownership;
its actual exit permits release only after local native cleanup also completes.
No transparent registration replay or authority restoration occurs. If the kernel
observer is unavailable, the adapter reports that limitation in its log and lost
IPC remains conservatively quarantined for the application lifetime. This does
not establish retirement of independent Android or native USB helper work.
[Separate-process validation](artifacts/2026-10-12-t1007/README.md) covers original
broker death, replacement isolation and held local native cleanup.

[Validation](artifacts/2026-10-10-t911/README.md) covers isolated broker/TLS traffic,
descriptor lifetime and bounded failures. T912/T908 still own session-listener
publication and host integration; T855/T857 physical acceptance remains pending.

## T912 session listener ownership

`Prepared::start_exported` is an explicit native TCP composition seam: it returns
the ordinary session runtime plus separately owned `RetainedListeners`. The
portable capture/input/attachment and lifecycle contracts do not gain OS handles.
The network adapter retains bound video/control capabilities and exports ordered
owned duplicates to registration adapters. Numeric ports describe their actual
bindings; an ephemeral bind now reports its assigned port rather than zero.

Ordinary session startup drops the extra export while its accept loops retain
their listeners. Registration startup retains its own duplicates through broker
retirement, independently of session-task retirement. The composition owner must
retire both domains before reusing a session; one domain's completion is not proof
for the other. Partial bind or capture startup failure drops all unpublished
listener owners before returning an error.

[Evidence](artifacts/2026-10-10-t912/README.md) retains fail-before-fix port reporting,
native descriptor lifetime, startup rollback and session lifecycle regressions.
T908 still joins authenticated peer discovery, session selection and registration.

## T916 registered display attachment authority

A `RegisteredRoute` binds exact credential, authenticated peer identity and local
generation under one lock. Credentials are required independently of legacy ADB
preferences. Only the composition owner holding exact current broker Active proof
may admit it. Stale route admission/close cannot alter its replacement, and native
counter exhaustion permanently closes the attachment rather than wrapping.

Close/drop invalidates old sockets and credential immediately. Same-peer renewal
retains negotiated geometry and desired display presence, allowing the configured
virtual display to survive a decoder/control route replacement; native cleanup
and fresh registration admission remain separate requirements. A different peer
resets geometry/presence. Whole-peer loss explicitly clears presence, while
absence or descriptive identity alone never restores tokenless authentication.

Explicit ADB fallback restores the configured legacy authentication policy with
fresh required credentials. Its composition owner must first retire the prior
native route/session ownership before reassigning a slot (T917/T908). Credential
revocation alone is not retirement proof. [Evidence](artifacts/2026-10-10-t916/README.md)
retains red/green concurrency, fallback and exhaustion regressions and native
per-function counters. Production monitor composition remains T908.

## T919 monitor retirement prerequisite

The existing monitor now retains each display slot after bounded logical session
stop until its returned native completion is actually complete. Route cleanup
runs before this final wait, and independent retirement jobs continue. The daemon
keeps its existing bounded shutdown behavior. [Regression and counters](artifacts/2026-10-10-t919/README.md)
prove blocked-native retention, sibling progress and final release. This closes
the pre-existing slot-reuse gap before shared ADB/USB admission under T917.

## T917 shared display slot admission

One portable `display_slots::Slots` owner now bounds the existing host monitor's
ADB preparations, assignments and retirements. Authenticated peers use a distinct
typed owner; an ADB serial spelling a certificate fingerprint remains an ADB
identity. The existing `max_tablets` range (1–4, default 1) remains the capacity
control. The bounded slot scan needs no extra indexes or native capture types.

Owner decision, 2026-10-10: explicitly selected USB uses free capacity first;
otherwise it automatically replaces one ADB display. With multiple ADB displays,
the highest occupied extra slot is preferred, preserving the primary when
possible. An existing retirement is awaited before displacing more displays.
Native peers never displace one another implicitly. Pairing or a descriptive
snapshot alone grants no display authority; T908 supplies selected connection
intent and exact registration proof.

Reservations precede native startup. Cancellation, changed selection and peer
loss do not free a ticket. Existing ADB retirement waits for its owned mutation,
route cleanup and extra-session native completion before returning the exact
non-wrapping ticket. Late completion cannot release a replacement. Primary ADB
handoff reuses the daemon-owned primary runtime; it does not create a second
capture owner. USB registration retirement and capture gates must still be joined
by T908 before native slot reuse. Counter exhaustion preserves working displays
instead of evicting an owner that cannot be replaced.

Legacy primary selection cannot invalidate a slot reserved for native display.
A failed unpublished extra-session startup releases only its own reservation.
Tests cover selection changes, mixed owners, full capacity, invalid indices and
identities, delayed cleanup, stale completion, reconnect and existing ADB
behavior. [Evidence](artifacts/2026-10-10-t917/README.md) includes two draft
fail-before-fix regressions and per-function counters. Live USB production
composition remains T908; no tablet acceptance or resource-use gain is claimed.

## T920 registered display renewal owner

`registered_display::Display` joins the portable registration client and attachment
contracts without native handles. Its registration port must return promptly;
a startup error proves no registration was exposed. Uncertain native ownership
must instead return a retained client whose retirement stays incomplete. The
caller retains the separate capacity ticket and session until both domains retire.

Only a valid exact Active route admits display. Changed route IDs, malformed
counters, inconsistent status and terminal phases revoke socket authority. Repeated
Active polls do not notify capture again. Channel/decoder reconnect retains desired
presence and geometry while waiting for remote AND native retirement, then retries
with fresh entropy. Retry is explicit configuration, positive and at most 60 seconds;
its absolute deadline does not slide on polls or failures. T908 supplies the default
and native entropy/registration adapters; no production wiring is claimed here.

Whole-display close removes its own presence/configuration and requests registration
cleanup without waiting for native I/O. Generation-scoped revoked leases preserve
cleanup authority across backoff. Conditional renewal compares and advances the
attachment generation under one lock; an obsolete owner cannot overwrite or detach
a replacement, even after native completion or during concurrent renewal. Lost
local authority ends renewal. An incomplete client keeps the display Retiring.

[Evidence](artifacts/2026-10-10-t920/README.md) retains permanent red/green stale-close,
stale-retry, retry-window replacement and invalid-route regressions, concurrency
coverage and native per-function counters. Linux daemon composition remains T908;
T921 rejects ambiguous same-certificate link selection before that integration.

## T921 unambiguous registration target

Local registration identifies a certificate peer, not a physical USB location.
The broker now requires exactly one matching authenticated link before reserving
endpoints or allocating an owner ID. Two selected links proving the same certificate
are ambiguous and cannot receive a new registration by arbitrary map order. Existing
registrations retain their exact connection; unrelated peers remain usable. Once
one duplicate loses authority, the remaining authenticated link is usable again.
T908 must also filter ambiguous candidates before preempting an ADB display.

[Real TLS fixture evidence](artifacts/2026-10-10-t921/README.md) retains the permanent
fail-before-fix regression, independent-peer and single-link recovery checks,
actual native shutdown, and per-function counters. No physical USB trial occurred.

## T922 transport-independent display status

Display assignment status now distinguishes `Identity::Adb(serial)` from
`Identity::UsbPeer(peer)`. Existing ADB JSON retains its `serial` field and port/slot
shape; native records carry `peer` instead. The shared boundary rejects missing or
ambiguous identities, unknown fields, invalid certificate fingerprints, control
characters and oversized ADB serials, slots outside 0–3, and zero/equal ports.
Serialization borrows identity text instead of allocating another copy.

Linux GUI status reports native assignments independently of ADB installation,
inventory success or matching aliases. Native-only assignments never invoke ADB.
Mixed lists preserve native status when ADB inventory fails, while ADB entries
still require a reachable inventory record. Tray transport classification and
doctor dispatch inspect the typed identity; native peers never become Wi-Fi/ADB
candidates or receive ADB device commands. Labels abbreviate fingerprints for
presentation only; status is descriptive and grants no registration authority.

Native publication and display composition remain T908. Windows consumers migrate
to the shared schema, but Windows native USB remains unsupported; its native
status-adapter validation remains tracked under T902. T923 now bounds Linux status snapshots to 65,536 serialized bytes and four
unique display slots before acceptance. Publication validates batches before
changing retained state, preserves rollback on write failure, and keeps the
PID/start-time liveness checks. [Boundary regressions and native counters](artifacts/2026-10-16-t923/README.md) cover the Linux change; status still grants
no media authority.

[Regression and counter evidence](artifacts/2026-10-10-t922/README.md) covers the
shared schema and changed Linux consumers. Native Windows test checking exposed
an older fixture initializer defect, retained separately as T926.

</details>

<details>
<summary>Display composition and allocation evidence</summary>


## T990 immutable media endpoint metadata

The shared Android media access adapter now projects typed endpoint metadata
once per exact publication. Choice or peer replacement reprojects equal-looking
metadata, withdrawal clears it, and current authentication, publication identity
and target matching remain necessary on every capture. The bounded local JVM
fixture reduces median allocation from approximately 21.4 KB to 24 bytes per
capture; this is not Android power or physical media acceptance evidence.
[Permanent regressions, measurements and native per-method counters](artifacts/2026-10-16-t990/README.md)
retain the evidence and its limits.

## T987 completed producer scratch reuse

Local channel producers now reuse completed partial/empty-read scratch only after
pending copied bytes are accepted. Full blocks permanently transfer their own
arrays and continue using independent storage for subsequent reads. Cancellation
and timeout cannot release native ownership, and stale completion rejection
still uses exact request identity even when array storage is reused.
The bounded local JVM fixture saves one 65,552-byte allocation per completed
partial/empty read with a 65,536-byte block. Held idle reads and full-block
allocation are unchanged. [Permanent regressions and native counters](artifacts/2026-10-16-t987/README.md)
retain the measured scope; physical media/power acceptance remains separate.

## T924 selected USB discovery lifetime

One portable `connection_discovery::Discovery` owns a nonblocking broker-control client.
It waits for actual native retirement before replacing failed work, with an explicit
positive retry interval capped at 60 seconds and absolute deadlines. Counter/clock
exhaustion does not create replacement work. Bounded failure status remains visible
through retry; native completion cannot continue to advertise Ready.

Only complete Ready/Busy snapshots expose authenticated candidate intent. New
admission rejects ambiguous same-certificate links before any ADB preemption.
Existing registrations retain their exact authenticated connection while an
additional location proves the same certificate. Connection/ticket replacement,
authority loss and broker lifetime changes invalidate that exact membership.
Opaque lifetime tokens distinguish equal counters across restarts without keeping
old device/trust snapshots alive. Media still requires T920 Active registration.

Linux launch-path resolution now has one owner, reused by existing GUI composition
and available to daemon composition. The original T894 path regression moves into
that native adapter and remains in the normal host suite. Paths resolve configured
absolute roots and sibling executables; release discovery remains deferred T861.

[Evidence](artifacts/2026-10-10-t924/README.md) includes permanent draft red/green
regressions, bounded candidate/clock tests, native client retirement, per-function
counters and offline Windows checking. T925 joins retained display resources;
T908 connects the source and ownership policy to the production daemon.

## T925 joined registration and session retirement

`registered_session::Session` retains one candidate, capacity ticket, registration
owner and native work binding. A separate reservation contract validates preflight
and revalidates after native startup; cancelled startup retains cleanup without
touching replacement attachment authority. Status appears only for the exact Active
registration with healthy native work. Registration renewal preserves geometry and
capture ownership while requiring fresh credentials.

Whole-session close is prompt and idempotent. Capacity remains reserved until both
registration and native work actually retire, and composition must drop retained
listener capabilities before releasing the ticket. Extra runtime bindings wait for
supervisor and native completion. Primary bindings leave daemon-owned capture alive.
The Linux registration adapter pins original listeners while supplying duplicates
to the native broker. Neither portable lifecycle interface exposes OS handles or
concrete capture/UI/storage internals.

[Permanent regression and counter evidence](artifacts/2026-10-11-t925/README.md)
includes two draft fail-before-fix cases, native port ownership, real broker TLS,
bounded invalid inputs and individual coverage. Production daemon composition
remains T908; physical joined display/touch acceptance remains T857.

## T927 portable connection coordination

`display_connections::Connections` processes selected authenticated peers independently
and owns each startup admission and joined session through its exact capacity ticket.
Ambiguous new peers cannot preempt ADB; existing exact links remain owned. Native
composition retains the opaque admission during startup and may release a failed
startup only after proving no exposure and complete cleanup. Late binding always
transfers ownership, including cancellation and authority loss.

Every poll honors closing/stale tickets and invalidated source authority. Reaping
destroys retained listener capabilities before releasing capacity. Absolute retries
cannot slide or spin on clock exhaustion; per-peer failure does not starve other
peers. [Permanent regression and counter evidence](artifacts/2026-10-11-t927/README.md)
covers multiple peers, cancellation, both cleanup orders, failure isolation and
invalid bounds. Linux daemon composition remains T908 and tablet acceptance T857.

## T908 Linux daemon display integration

With `accessory-transport`, the Linux daemon composes authenticated selected USB
discovery with its existing capacity owner and actual exported session listeners.
Primary assignments reuse daemon-owned capture; extra sessions start independently
on demand through the same specification as ADB. A separate native timer observes
registration and actual retirement without increasing ADB inventory polling.
Selected USB uses free capacity first, otherwise retires one ADB display and waits
for its owned cleanup. New ambiguous candidates cannot preempt ADB. Active status
uses the authenticated peer identity and actual configured listener ports.

Late startup and source loss transfer ownership into closing sessions; listener
capabilities remain pinned until registration and native work retire. Startup
panic originally quarantined its ticket while other peers progressed. T928 now
retains independent original startup completion before task exposure and recovers
only after the task is joined and actual native cleanup completes; an unknown
startup without that proof remains quarantined. Default builds preserve ADB behavior. Native builds describe missing ADB as unavailable optional discovery (T929);
idle discovery allocation evaluation remains T930.

[Evidence](artifacts/2026-10-11-t908/README.md) covers permanent fail-before-fix
listener-handoff validation, real TLS registration and actual video/WebSocket
protocols, fresh credentials, synthetic frame ACK and touch, failure isolation,
shutdown, full native/default suites and per-function counters. Physical Android
display/touch acceptance remains T857 with postponed T855 pairing. Native USB is
still experimental; Windows native USB remains unsupported under T902.

## T929 optional ADB diagnostics

Native USB builds report missing ADB as unavailable optional automatic discovery;
direct USB does not require it. Default builds retain the install/restart guidance.
Discovery/retry behavior is unchanged. [Permanent red/green regression and counters](artifacts/2026-10-11-t929/README.md) cover both build configurations.

</details>

<details>
<summary>Camera consent, endpoint and native retirement reference</summary>


## T931 portable camera invitation boundary

Camera capture sessions depend on an independent invitation interface; the ADB
adapter accepts portable profiles and retains its own OS/mapping cleanup. Explicit
USB peer selection is separate from display selection and mutually exclusive with
an ADB serial. Existing saved settings and automatic ADB selection remain valid.
Checked camera wire projection preserves remote controls; rotation/mirror remain
host decoder transforms. Native camera requests currently fail as unsupported
before output ownership; T933 supplies that adapter and T858 production controls.

[Contract regressions and counters](artifacts/2026-10-11-t931/README.md) include
fail-before-fix target validation, bounded invalid inputs and preserved actual
codec/feedback and private native cleanup fixtures. Android consent is T934;
Android uplink/worker integration is T932. Prerequisites do not complete T858.

## T934 camera consent ownership

One policy owns each offered camera lease and retained permission prompt. Opening
requires current local intent, OS permission and original runtime authority;
capture additionally requires actual protocol admission. A callback must match
the exact prompt and current foreground context. Local stop, denial, permission
loss and connection loss emit explicit reject/cancel while retaining cleanup
ownership. Background capture requires both host request and local allowance.

[Permanent invalid-input, lifecycle and native counter evidence](artifacts/2026-10-11-t934/README.md) covers 639 connection tests, including equal-counter
replacement and preparation/capture revalidation. Local endpoint/IPC adapters are
T935/T936; isolated capture/capability composition is T932. Production camera
support and physical acceptance remain incomplete under T858.

## T935 camera local endpoint ownership

A camera group owns one channel and locally allocated loopback port. Explicit
consent is rechecked before opening/admission; actual protocol admission remains
independent. Permission/provider loss closes only camera and retains native
listener/pump ownership until their actual retirement. An unopened group cannot
publish Prepared. The default permit supports display only.

[Permanent red/green regressions, real TCP camera greeting/feedback and counters](artifacts/2026-10-11-t935/README.md) cover 650 connection tests. Local ownership composition is T937; private IPC
composition is T936; hardware capture and its separate actual-worker retirement
proof are T932. Production camera capability remains unavailable until that
integration; physical acceptance remains T858.

## T937 camera controller and joined retirement

Camera retains permission-pending ownership without opening native endpoints.
Portable choices and permission results match the exact original runtime lease,
its pending deadline and retained prompt. Focused ownership/projection/control
contracts preserve independently operating display and default display-only
capabilities.

Route publication records a possible capture consumer before credentials leave
the owner. Closing joins actual local endpoint/pump retirement with exact external
capture-consumer completion, accepting retained cleanup after connection stop.
Neither cancellation nor TCP EOF can release that claim. Either cleanup order
works; a stalled camera consumer quarantines camera while display continues.

[Permanent red/green, real local TCP and individual native counter evidence](artifacts/2026-10-11-t937/README.md)
covers 662 connection tests. Private worker/IPC integration is T936; actual isolated
hardware-worker proof and capture enablement are T932. Production camera support
and physical acceptance remain incomplete under T858.

## T939 private camera metadata schema

Camera offers carry validated lease/profile/pending metadata without credentials.
Admitted route metadata carries one local port and private credential; consent,
permission-result and actual consumer-retirement commands retain exact camera
leases. Canonical management profiles and shared lease validation own bounds.
Existing display tags/bytes remain unchanged; no media travels through Binder.

[Permanent bounded invalid-input, real Binder/Parcel and native counter evidence](artifacts/2026-10-11-t939/README.md)
covers 673 connection tests. These parsed values grant no native permission or
original worker authority. Camera runtime dispatch is composed in T940; main-process presentation is T941 and joined private integration T936.
Hardware capture/capability enablement and physical acceptance remain T932/T858.

## T940 retained camera runtime and actor controls

Focused local projection/control interfaces expose only current original-connection
camera offers and actually admitted routes. Permission replies resolve inside the
original owner through its exact pending prompt. Publication emits transitions
and revokes camera independently of display; neither route closure nor actor stop
replaces actual native retirement.

The serialized actor accepts exact retained capture-consumer completion after
cancellation and processes it during cleanup. New consent and permission work
remain closed. [Permanent fail-before-fix, joined real TCP and native counter evidence](artifacts/2026-10-11-t940/README.md)
covers 683 connection tests. Default production capabilities remain display-only.
T941 relays terminal proof through private service/client IPC and main-process
admission/presentation; T936 verifies these joined layers. Actual hardware capture/proof is
T932, host adaptation T933 and physical acceptance T858.

## T941 camera presentation and retained private cleanup

Main admission retains exposed camera cleanup separately from route visibility.
After logical stop, only the exact closed published consumer claim can use the
original worker's bounded terminal relay. Private service controls remain available
during native retirement; post-stop client delivery follows the original STOP.
Blocked IPC remains owned through actual Binder death until its own call exits.
No terminal relay can bind or start a replacement.

Presentation binds permission choices to exact original generation/reference
identity. Closed owners cannot replay routes or clear replacements; new owners may
change profiles. Camera closure preserves display, while stop/revoke/peer changes
clear camera immediately. [Permanent red/green, bounded real Binder/Parcel and native counters](artifacts/2026-10-11-t941/README.md)
cover 699 connection tests. T936 verifies private IPC joined with the actual local camera
channel. Production capabilities remain display-only pending actual hardware
capture/proof under T932; host adaptation is T933 and physical acceptance T858.

## T936 joined private camera transport

The portable owner, schemas, actor, original worker IPC and presentation are
composed. [Permanent joined service/Binder, actor, mux and real local TCP evidence](artifacts/2026-10-11-t936/README.md)
covers 705 connection tests: greeting/feedback, denied camera with independent
display, late permission rejection and retained cleanup after cancellation.

Fixture USB permission/pairing authority is synthetic and process death simulated;
hardware capture is never started. These results establish private transport and
lifecycle composition, not physical camera/codec/native USB acceptance. Production
capabilities remain display-only until T932 supplies Activity/isolated capture and
actual hardware-worker completion. Host adaptation remains T933 and physical
acceptance T858 with postponed T855/native T863 prerequisites.

## T885 actual isolated media-worker retirement

Legacy isolated media capture now treats framework binding loss as execution
failure, retaining the original Binder until actual process death. Native START,
STOP and EXIT calls remain owned through completion; blocked STOP cannot consume
the independent EXIT timer. Failed cleanup retains its binding/jobs, and failed
unbind cannot report success on retry. Ended or timeout never proves retirement.

[Permanent red/green, bounded input and native counter evidence](artifacts/2026-10-11-t885/README.md)
covers 924 offline connection/media/camera/audio/display/resource tests and all
30 scoped methods. Synthetic Binder death and blocked calls establish adapter
ownership, not physical capture acceptance. T942 separates successful native
retirement notification, T943 adapts admitted capture, T944 composes Activity
permissions, and T932 joins/enables production camera; T858 remains hardware
acceptance. Production camera capability remains disabled.

## T942 distinct resource retirement notifications

ResourceLane keeps execution-ended callbacks separate from successful actual
retirement and safe no-start notifications. Failed retirement never publishes
proof. Unopened pending requests are retired explicitly when superseded, stopped
or rejected before dispatch. Factories construct lazy wrappers without native
acquisition. Observer Exceptions cannot skip cleanup or open overlapping owners;
reentrant reporting observes the same single-owner admission gate.

[Permanent red/green, 256-step bounded properties and native counters](artifacts/2026-10-11-t942/README.md)
cover 934 offline tests and all 23 scoped methods. Fatal Errors remain propagated;
T947 closes their native ownership retention gap. T943 supplies portable capture
binding and T948 binds claims to original connection attempts;
T944 handles Activity/permission and T932 enables the joined composition. Camera
capabilities remain disabled; physical acceptance stays T858.

## T947 fatal failure ownership

Execution-ended Errors cannot skip actual native retirement. Fatal release instead
retains the original run, quarantines its lane and propagates the original failure
without granting proof or replacement. An unopened pending request still has safe
no-start proof; independent lanes continue. Missing native proof never clears an
unconfirmed owner. Fatal VM failures are not converted into successful cleanup.

[Permanent fail-before-fix regressions and native counters](artifacts/2026-10-11-t947/README.md)
cover 937 offline tests and all 28 scoped methods. Synthetic JVM failures qualify
ownership behavior; they do not qualify real heap exhaustion or physical camera
failure. Original error identity remains in the guard; coroutine handler evidence
preserves class, message and original provenance across stack recovery. Camera
capabilities remain disabled pending T943/T948/T944/T932; physical acceptance T858.

## T943 portable capture ownership

Camera capture contracts carry validated local metadata and focused original-owner
claims independently of USB, UI and native backend implementations. Each possible
native request retains one claim through actual resource-lane retirement or safe
no-start; lens changes do not let one retired worker release a live successor.
Lazy native creation rechecks permission and that exact claim before opening.
Invalid lifecycle sequences cannot overwrite an owned worker or reopen after stop.

Explicit targets take precedence while preserving the latest ADB fallback.
Equal metadata cannot revive old target identity; status and completion remain
scoped to their original capture. Local stop/permission loss revoke original
camera only. Failed actual native exit retains its claim and blocks replacement;
background/front/rear controls and independent resource ownership remain.

[Permanent red/green, bounded input and individual native counter evidence](artifacts/2026-10-11-t943/README.md)
covers 955 offline tests and all 37 scoped methods. These target/native
authorities are synthetic; production capabilities remain display-only. T948
supplies original USB-attempt/profile mapping, T944 Activity/permission adapters
and T932 joined capability enablement. Physical camera acceptance remains T858.

## T948 original connection camera authority

ConnectionBinding exposes portable camera targets from each exact original USB
worker, with validated profile/credential projection and original presentation
identity for consent/permission controls. All possible native lens requests retain
separate claims. Published route closure joins every actual retirement/no-start
before consumer completion; TCP EOF and execution end cannot substitute. UI
replacement invalidates current capture immediately without redirecting late proof
through the replacement worker. Duplicate metadata preserves target identity;
foreign, conflicting and retired metadata cannot reopen it.

One unresolved owner and a scalar watermark bound session history. Terminal
completion is independently retained and retried with bounded backoff, outside
ownership locks, until accepted or actual original worker retirement joins the
relay. Rejected or blocked control cannot authorize resource reuse. Camera stop
preserves display and the authenticated connection.

[Permanent red/green and native counter evidence](artifacts/2026-10-11-t948/README.md)
covers 973 offline tests, all 45 scoped methods and 7 authored constructors,
including private Binder/actor and real loopback composition on simulated API
27/34. T944 supplies Activity/permission lifecycle integration and T932 enables
the joined production camera capability. Real camera/accessory acceptance remains
T858/T863. At T948 the capability mask was display-only; T932 subsequently enabled
camera (mask 3). Current `AndroidConnectionWorker.kt::tabletConnectionRun`
advertises all four resources (mask 15) under T998. This advertisement does not
establish physical debugging-off media acceptance.

## T949 portable local camera consent and prompt ownership

Portable CameraConsentPolicy separates local foreground/enable/background choices
and fresh permission from original transport authority. An opaque original lifetime
preserves intent across its own publications; source replacement clears it.
Background requires both requested profile policy and explicit local consent;
permission loss closes capture or preparing consent without requesting a dialog
in the background. Permission callbacks resample current permission and cannot
redirect intent through another publication.

CameraPermissionPrompts retains one attached launcher and pending action using
exact attachment/action/prompt identities. Old detach cannot clear a replacement;
stale, forged, cancelled and duplicate results cannot approve capture. Failed or
synchronous launch cannot retain/replay a slot, and replacement cannot leave policy
waiting for a discarded SDK prompt. Its SDK adapter must retain the original
outstanding result independently of logical cancellation.

[Permanent red/green and individual native counter evidence](artifacts/2026-10-11-t949/README.md)
covers 985 offline tests, all 30 scoped methods and 9 authored constructors, plus
bounded Boolean lifecycle and invalid-offer tests. Android SDK/Activity/process
observation wiring remains T944; joined native capture/capability enablement T932
and real camera/accessory acceptance T858/T863. Existing MainActivity bare-boolean
legacy permission forwarding and old-Activity detach are explicitly retained for
T944, not claimed fixed by the portable policy.

## T944 application-owned camera consent observation

Original USB camera offers now project into independent local consent contracts.
Application-owned observation retains no Activity; exact peer/lease ownership
preserves intent through permission/admission and rejects replacement workers.
Fresh SDK permission checks retire revoked background capture on Activity stop
and return, preserving isolated cleanup and unrelated display/audio.

[Permanent red/green SDK, policy and native counter evidence](artifacts/2026-10-11-t944/README.md)
covers simulated API 27/34. Capture composition/capability enablement remains
T932; physical camera/provider acceptance remains T858/T863 and is postponed.

## T932 application-owned USB camera capture composition

The process camera owner now observes both original consent and admitted capture
publications. A portable selection adapter requires explicit local Start, fresh
SDK permission, current offer authority and foreground or explicitly allowed
background before native acquisition. Its opaque wrapper lifetime cannot revive
after withdrawal, even when identical metadata is republished. Unrelated status
updates preserve the wrapper and avoid restarting capture. Source failure/reset
revokes selection; the existing lane retains every actually created camera worker
until native retirement and forwards proof to the original connection worker.

At T932 the default composition enabled display plus camera (mask 3) and injected
the original resource authority into the camera controller; audio was unavailable
at that milestone. T933 subsequently implemented the host camera adapter, T973/T974
its production controls, and T978/T998/T999 both audio directions. Current mask is
15. Physical camera acceptance remains T858; T863 retains missing older-device
evidence. Owner postponed all live trials.

[Permanent regressions and native counters](artifacts/2026-10-11-t932/README.md)
cover 1,782 normal tests and all 2,498 Android source functions individually.


## T969 portable camera registration ownership

`camera_registration::CameraRegistration` selects one explicit unambiguous USB
peer through shared authenticated discovery. It validates the credential and
profile before native exposure, preserves original snapshot lifetime and exact
registration route, and observes Active independently of discovery. Failure or
withdrawal closes this owner without silently retargeting; a fresh invocation
supplies a fresh credential. Source and registration must both actually retire.
Control and registration factories are independent common contracts; native
listener capabilities remain in adapters. Existing display callers use those
same contracts and discovery owner. Linux camera pipeline wiring remains T933;
production controls and postponed joined acceptance remain T858.

[Native counter and regression evidence](artifacts/2026-10-11-t969/README.md).


## T933 Linux USB camera invitation and pipeline

The independent camera Connection contract adds lifetime supervision and cleanup
to invitation acceptance. Existing ADB mapping and camera media behavior remain
transport adapters. Linux USB binds one actual listener capability to the original
portable registration, uses a fresh credential per invocation, and supervises its
source and exact route independently of display. Stop/revocation/source loss ends
the pipeline; output workers and broker registration each retain their own actual
cleanup proof. A bounded cleanup wait never proves retirement, and Drop retains
uncertain original ownership in the retirement pool.

Private real mutual TLS/native broker acceptance forwards unchanged camera header,
packet and feedback framing; real H.264 and isolated device fixtures remain in the
normal suite. Default builds report USB camera unavailable before device ownership;
feature-enabled Linux builds accept explicit CLI USB peer selection. GUI transport
controls and joined physical camera acceptance remain T858, older provider evidence
T863, final acceptance T846. No native device trial was performed.

[Native source/object attestations, regressions and individual counters](artifacts/2026-10-11-t933/README.md).

### T975 shared original-permission boundary

The earlier T949/T944 milestone names `CameraPermission*` are historical. Current
code uses independent `LocalPermission*` contracts, mediator and SDK slot, shared
for resource adapters. Camera consent/foreground policy remains camera-owned;
original audio ownership was subsequent integration under T951 and is now joined
through T996–T999. Existing permanent
SDK identity tests and the full normal Android method gate pass unchanged.

### T976 shared media registration ownership

Current camera registration projection constructs a validated independent Request;
MediaRegistration owns exact source/route supervision and independently proven
cleanup for camera, microphone or speakers. The retained camera adapter uses this
one owner; display orchestration keeps its existing separate owner. Portable
audio request/schema qualification does not enable Android audio capability or
establish physical support. T977–T979/T998/T999 subsequently implemented audio
contracts/adapters in both directions; three
pre-existing management enum coverage gaps found by the full native shared suite
were resolved under T981: permanent bounded tag/audio-profile properties and a
fresh full common collection now pass the individual gate for all 10 management
methods. T976 evidence remains its historical partial result.

</details>

<details>
<summary>Shared audio consent, duplex isolation and fixture evidence</summary>


### Shared audio invitation boundary (T977)

Current camera/audio domains share `connection::media::{Target, Transports,
Invitation<P>, Connection<P>}`. Audio selectors persist exact full USB peer
identities independently by direction; old ADB defaults are preserved.
`AudioProfile::invitation_profile` projects the existing microphone/speaker
resource and processing/buffer/background schema, independent of clock negotiation
and native adapters. Native USB audio was unavailable at T977; T979 and T999 now
implement both directions. Selection never silently falls back to ADB. Retained offline evidence:
[contracts, default audio and camera adapter counters](artifacts/2026-10-11-t977/README.md).

### Shared original-owner Android consent (T982)

The T949 camera consent policy/observation is now the generic
`MediaConsentPolicy<O>` / `MediaConsentObservation<O>` implementation, with
independent `MediaAccessOffer`, `MediaAccessAuthority`, `MediaLocalConsent`,
`MediaConsentView<O>` and `MediaAccessControls<O>` contracts. Current camera
callers and permanent regressions migrate together; no duplicate audio policy,
compatibility wrapper or native implementation type enters these contracts.
`CameraAccessOffer` retains lens metadata; `AudioAccessOffer` validates direction
and flags and prevents speaker playback from requesting microphone SDK permission.
Original ownership and local/background consent are qualified separately for both
audio directions. At T982 native leased audio and production UI integration were pending;
T978/T979/T996–T999 subsequently implemented both directions. Physical acceptance
remains T860/T859/T846. Capability advertisement was display/camera only at T982;
current mask is 15. Earlier milestone type names and test counts describe historical
evidence. [Shared policy milestone qualification](artifacts/2026-10-11-t982/README.md).


### Joined Android speaker implementation (T983–T989, T985, T978; 2026-10-11)

The preceding milestone statements are historical. At T978 Android production
composition advertised display, camera and speakers (mask 11); T996–T998 now
compose original microphone consent/uplink and advertise all four resources
(mask 15). Host microphone uplink is implemented under T999; physical qualification remains T859. Shared original publication/consumer/consent ownership
feeds exact per-direction local Start/Stop/background controls and the isolated
speaker worker. Joined private service/Binder, TCP, clocked PCM and renderer
fixtures retain actual cleanup/process-death barriers through denial, cancellation,
worker failure/death and a blocked renderer while display remains available.
Native device/process-death signals in these fixtures are synthetic; no physical
or acoustic acceptance is claimed. Linux speaker composition remains T979 and
postponed physical acceptance T860/T846.


### T1000 automated joined duplex isolation (2026-10-11)

One original Android connection now joins simultaneous leased microphone, speaker
and display fixtures with separate native workers/consumers. Permanent API 27/34
regressions cover both directions transferring authenticated clocked PCM together,
either independent Stop, pending microphone denial, microphone native open failure
and worker death, a noncancellable read with actual cleanup held, responsive display
revocation, and clean generation replacement requiring fresh Start. The unaffected
speaker retains its exact original authority and private worker. Existing joined
microphone/speaker assertions remain.

One real private Linux mutual-TLS connection likewise owns both original audio
registrations, real loopback endpoints and independent synthetic native helpers.
Exact mono/stereo PCM and clocks reach their consumers; either Stop order keeps
sibling PCM advancing while the first remote consumer's retirement is held. Remote
revocation and actual local registration-owner destruction remain separate proofs.
The fixture drops each original registration only after exact remote revocation,
and waits for the retained native proof before declaring complete retirement.

[Fresh offline native counters and permanent fixtures](artifacts/2026-10-11-t1000/README.md)
qualify automated composition. USB permission, Android process death and hardware
audio devices are controlled synthetic evidence; physical/acoustic duplex and
debugging-off rendered/input acceptance remain postponed under T859/T846/T857.
No live USB/ADB, host services, installations or downloads occur.


### T1004 fixture input ownership and stable admission (2026-10-12)

T1000's intermittent admission timeout was a joined fixture mismatch. The fixture
previously called `TabletSessionRig.send`, draining host frames immediately from
the test thread. That could process Commit after the actor advanced local owners
but before separate publication reads: offer visibility disappeared before the
local ADMITTED event installed its route. `AudioClosed` then `AudioRoute` for the
same lease correctly could not revive the closed original presentation. Native
endpoint diagnostics showed no failure or cancellation and no capture worker.

Production `ConnectionSessionRunner.readComplete` delivers frames only inside
`advance`, followed by the same actor turn's local-resource advancement. The joined
fixture now queues host Offer/Commit/retirement frames until that turn; host mux
state stays independent. This does not relax closed-owner or native proof rules
and does not change production code to accommodate an invalid interleaving.

Permanent deterministic API 27/34 regressions fail before the queue fix and pass
unchanged after it for all resource kinds. A bounded 32-cycle duplex admission
case includes pending camera withdrawal and checks exact original display/audio
authority, authenticated PCM and independent native owners. Existing joined
camera/microphone/speaker, Stop, failure/death and held cleanup assertions remain.
[Fresh ordinary suite, native counters and red/green evidence](artifacts/2026-10-12-t1004/README.md).
Physical acceptance remains postponed.

</details>

<details>
<summary>Display startup recovery and original native completion</summary>


## T928 independent display startup recovery (2026-10-12)

Linux USB composition retains an exact portable admission recovery observer outside
the startup task. Extra native session capacity is reserved before exposing the
future; its observer follows the original partial session workers into actual
retirement. The shared primary instead reserves one local binding-task owner and
reuses its existing runtime, so `BLENT_SESSION_LIMIT=1` still admits that display.
Only newly created extra sessions consume additional native session capacity.
The composition pairs results with original Tokio task identities. Panic and
cancellation move that observer to independently polled retirement; neither result
proves completion. Ordinary errors also retain unfinished native cleanup. Startup
construction installs its worker owner before spawning servers/gates/auxiliary work.
Legacy and retained server adapters share pure listener-work construction, while
the retained adapter records each worker immediately after spawning.

Only a joined task and completed original native observer permit capacity recovery.
The portable coordinator additionally checks the exact reserved ticket; an old
completed observer cannot retire a replacement in the same slot. Retry deadlines
remain absolute, current peer authority is revalidated on fresh admission, and
stalled cleanup leaves other peers progressing. The original T908 unknown-startup
quarantine regression remains unchanged: no independently registered observer
means no proven recovery. Broker registration IPC-loss recovery is implemented under T1007; activity
lifecycle integration remains T914/T1008–T1011.

Permanent tests cover retained native work after panic, cancellation before
publication, shared-primary admission with one native session slot, bounded
extra-session and shared-task capacity exhaustion, partial listener rollback after capture
constructor failure, and repeated stale proof against a new ticket. The native
panic test fails before recovery and passes unchanged afterward.
[Native evidence](artifacts/2026-10-12-t928/README.md) records source fingerprints,
normal-suite checks, native individual counters and complexity. Real devices,
production host services and physical acceptance remain untouched/postponed.

</details>

### November 29 broker resource offers

Once the tablet advertises its capability mask, the broker rejects excluded
resource registrations before allocating a local resource slot or sending an
offer. Offers sent while the first advertisement is in flight follow the
existing tablet-side check. The advertisement never replaces resource consent.
T1604 exercises all 16 masks against all four resource types, including emitted
offers, and the fragmented and duplicate advertisement tests remain in place.
