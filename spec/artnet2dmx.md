
---

# Implementation Specification: `artnet2dmx`

## 1. Objective

Implement a production-grade Rust CLI application named `artnet2dmx`.

The program must:
- receive Art-Net packets over UDP on port `6454`
- map Art-Net universes to FT4232H output ports
- continuously transmit DMX512 frames through an FT4232H-based USB interface
- run reliably on Raspberry Pi 2 with low CPU and memory usage
- prioritize deterministic behavior, low latency, and minimal steady-state allocations

This program is a unidirectional Art-Net → DMX512 bridge.

---

## 2. Target Platform

### Hardware
- Raspberry Pi 2
- ARMv7
- 1 GB RAM
- FTDI FT4232H USB adapter

### Operating System
- Linux / Raspberry Pi OS

### Runtime constraints
- Must be lightweight
- Avoid heap allocation in the hot path after startup
- Avoid unnecessary async/runtime overhead if a simpler threaded model is sufficient
- Minimize packet-to-buffer latency
- Keep DMX output timing stable and predictable

---

## 3. Hardware Assumptions

The FT4232H device is assumed to be connected to external DMX-compatible RS-485 transceiver hardware.

### Port mapping
Use the FT4232H UART ports as follows:
- `output_channel: 0` → Port A
- `output_channel: 1` → Port B
- `output_channel: 2` → Port C
- `output_channel: 3` → Port D

### Important assumption
The software is responsible for UART/DMX framing and break generation, but not for designing or managing external RS-485 circuitry unless required by the selected FTDI backend.

If transceiver direction control is needed, implement it only if supported by the chosen FTDI backend and keep it isolated behind the DMX backend abstraction.

---

## 4. Functional Scope

## 4.1 CLI requirements

Use `clap` derive API.

Support the following options:

- `--output <DEVICE>` / `-o`
  - Select a specific FT4232H device
  - Accept serial number, index, or implementation-defined device selector
  - If omitted, auto-select the first compatible FT4232H device

- `--config <PATH>` / `-c`
  - Optional path to a YAML configuration file

- `--bind <INTERFACE_OR_IP>` / `-b`
  - Network interface name or IP address used for Art-Net UDP binding/advertisement
  - If omitted, use automatic detection
  - If detection is ambiguous, bind to `0.0.0.0`

- `--log-level <LEVEL>`
  - Optional
  - One of: `error`, `warn`, `info`, `debug`, `trace`
  - Default: `info`

### CLI behavior
- Invalid arguments must produce readable errors and non-zero exit code
- `--help` must be supported automatically via `clap`

---

## 4.2 Configuration file requirements

If `--config` is provided, load YAML configuration using `serde` + `serde_yaml`.

If no config is provided, use default mapping:
- Art-Net universe `0` → output channel `0`

### YAML schema
```yaml
bind: "192.168.1.50"
refresh_hz: 40
frame_timeout_ms: 0
timeout_behavior: "hold"
mappings:
  - universe: 0
    output_channel: 0
  - universe: 1
    output_channel: 1
```

### Fields

#### `bind`
Optional string.
Overrides CLI/network auto-detection only if CLI `--bind` is not set.

#### `refresh_hz`
Optional integer.
Default: `40`

Defines the DMX refresh rate per active output.

#### `frame_timeout_ms`
Optional integer.
Default: `0`

- `0` means no timeout
- If > 0, the output enters timeout behavior when no ArtDmx has been received for the mapped universe within the configured interval

#### `timeout_behavior`
Optional string.
Allowed values:
- `hold`
- `zero`

Default: `hold`

Behavior on timeout:
- `hold`: continue transmitting the last frame
- `zero`: transmit a zeroed frame

#### `mappings`
Required if config file is present.
List of mappings:
- `universe`: integer
- `output_channel`: integer 0..3

### Validation rules
Fail startup with a clear error if:
- `output_channel` is outside `0..3`
- the same universe appears more than once
- the same output channel appears more than once
- `refresh_hz == 0`
- `timeout_behavior` is invalid
- mappings list is empty

---

## 5. Art-Net protocol requirements

## 5.1 UDP transport
- Bind UDP socket to port `6454`
- Use IPv4
- Receive Art-Net packets from any source
- Ignore packets that are too short or malformed
- Never panic due to invalid network input

## 5.2 Supported Art-Net packet types
Implement support for:
- `ArtPoll`
- `ArtDmx`

Unsupported Art-Net opcodes must be safely ignored.

## 5.3 `ArtPoll` behavior
When receiving `ArtPoll`, send a valid `ArtPollReply`.

The reply should:
- identify the node as an Art-Net to DMX bridge
- advertise up to 4 output ports corresponding to FT4232H A/B/C/D
- include the IP address currently used by the program if known
- degrade gracefully if some fields are approximated or static in v1

If full ArtPollReply support is too complex for initial implementation, structure the code so it can be added cleanly, but v1 should still parse and count `ArtPoll`.

## 5.4 `ArtDmx` behavior
For each valid `ArtDmx` packet:
- decode universe value
- locate configured output mapping
- update the latest DMX frame buffer for that output

### Universe addressing
Use a flat integer universe field in configuration and internal mapping.

Interpret this as the Art-Net port-address universe value used by typical controllers.

For v1:
- support universe range `0..=32767`
- do not expose separate `net/subnet/universe` fields in config

### Frame update semantics
- DMX start code must be `0x00`
- Support up to 512 DMX channel bytes
- If ArtDmx payload length is `N`, then:
  - channels `1..=N` are copied from the packet
  - channels `N+1..=512` are set to `0`

This avoids stale channel values from previous frames.

### Sequence field
- Parse ArtDmx sequence if present
- Track sequence statistics if easy
- Do not block or reorder output based on sequence

### `ArtSync`
- Ignore in v1
- Code should be structured so support can be added later

---

## 6. DMX512 output requirements

## 6.1 General behavior
Each active output channel must run a continuous DMX transmit loop.

Do not transmit only when Art-Net packets arrive.

Each output continuously emits the latest available frame at the configured `refresh_hz`.

Default:
- `40 Hz`

## 6.2 DMX framing requirements
Transmit standard DMX512-compatible frames using:
- baud rate: `250000`
- data bits: `8`
- parity: none
- stop bits: `2`

Each DMX frame contains:
- break
- mark after break
- start code `0x00`
- up to 512 channel bytes

## 6.3 Timing requirements
Target these minimums:
- Break: at least `88 µs`
- Mark After Break: at least `8 µs`

Use FTDI-supported break control if available.

Because this is Linux userspace on Raspberry Pi, timing is best-effort, but implementation should aim for stable DMX output and avoid excessive jitter.

## 6.4 Output buffer model
For each output channel:
- maintain a preallocated latest-frame buffer
- transmitter reads the latest complete frame before each send cycle
- latest state wins
- avoid queueing an arbitrary number of full frames

Preferred model:
- double-buffer or shared fixed-size buffer with synchronization
- no unbounded queues

## 6.5 Timeout behavior
For each mapped output:
- track last ArtDmx update timestamp
- if `frame_timeout_ms > 0` and timeout expires:
  - `hold`: keep transmitting the last frame
  - `zero`: transmit zeroed channel data

---

## 7. Concurrency architecture

Use a simple, low-overhead architecture.

Preferred implementation:
- 1 network receive thread
- 1 DMX transmit thread per active output channel
- 1 stats thread
- signal handling for shutdown

A Tokio runtime is not required unless the agent has a strong reason and can justify that it does not increase footprint or jitter.

### Required properties
- network receive path must not block on USB writes
- output threads must not starve packet reception
- avoid allocations in steady-state packet handling
- use bounded communication or shared latest-state buffers
- latest frame should replace old pending state rather than building backlog

---

## 8. Device selection and FTDI backend

## 8.1 Backend abstraction
Implement a DMX backend abstraction so hardware access is isolated from protocol logic.

Suggested modules:
- `dmx.rs` → high-level DMX output management
- `ftdi.rs` → FT4232H-specific implementation

Suggested trait shape:
- open/configure output
- send DMX frame
- generate break
- close/reset

This does not need to be overengineered, but protocol logic must not be tightly coupled to one specific FTDI crate.

## 8.2 FTDI library
Preferred backend:
- `libftd2xx` if available and practical

Alternative:
- `libftdi`-based crate if needed

The code should be written so the backend can be changed later with minimal impact.

## 8.3 Device selection behavior
`--output` may refer to:
- serial number
- device index
- backend-defined selector

If omitted:
- auto-select the first compatible FT4232H device

Fail clearly if:
- no compatible device is found
- selected device cannot be opened
- required channel configuration fails

---

## 9. Network binding behavior

Binding rules:
- If `--bind` is an IPv4 address, bind to that address
- If `--bind` is an interface name, resolve its IPv4 address if possible
- If CLI bind is absent and config bind exists, use config bind
- If neither is set, attempt auto-detection
- If auto-detection fails or is ambiguous, bind to `0.0.0.0`

For Art-Net compatibility:
- receiving from `0.0.0.0:6454` is acceptable
- if needed, use the detected local IP for ArtPollReply advertisement

Do not fail startup solely because interface auto-detection is imperfect.

---

## 10. Statistics and observability

Every 5 seconds, log a compact stats line to stdout.

Include at least:
- ArtPoll packets received in interval
- ArtDmx packets received in interval
- malformed packets in interval
- DMX frames transmitted per output in interval
- total channel updates or changed slots in interval
- FTDI/backend write errors in interval

Optional if cheap:
- approximate processing latency
- CPU usage
- memory usage
- out-of-order ArtDmx sequence count

Do not perform expensive system inspection in the hot path.

---

## 11. Error handling and recovery

## 11.1 General
- No panics for expected runtime failures
- Use structured error types
- Return readable messages
- Exit non-zero on fatal startup errors

## 11.2 FTDI disconnect handling
If FTDI device disconnects during runtime:
- log a clear error
- continue attempting reconnection periodically
- restore output threads when possible

If reconnection is too complex in v1, fail gracefully with a clear fatal error, but keep the code organized so reconnection can be added.

## 11.3 Network issues
If interface/address changes or UDP socket errors occur:
- log error
- attempt to recreate socket if feasible
- otherwise exit with clear message

---

## 12. Shutdown behavior

Handle:
- `SIGINT`
- `SIGTERM`

On shutdown:
- stop receiver thread
- stop DMX transmit threads
- reset/close FTDI channels cleanly
- ensure break state is cleared if relevant
- join worker threads with a reasonable timeout
- exit cleanly

Default shutdown behavior:
- stop transmitting and close device
- do not send an automatic blackout frame unless explicitly implemented later

---

## 13. Required code organization

Provide the project with these files at minimum:
- `src/main.rs`
- `src/config.rs`
- `src/artnet.rs`
- `src/dmx.rs`
- `src/stats.rs`

Recommended additional files:
- `src/ftdi.rs`
- `src/error.rs`

### Module responsibilities

#### `main.rs`
- CLI parsing
- logging init
- config loading
- startup wiring
- shutdown coordination

#### `config.rs`
- config structs
- YAML parsing
- validation
- default values

#### `artnet.rs`
- packet definitions/parsing
- opcode handling
- ArtPollReply encoding if implemented

#### `dmx.rs`
- output manager
- per-output state
- transmit loop
- backend abstraction

#### `ftdi.rs`
- FT4232H backend implementation
- device enumeration/open/configuration/write/reset

#### `stats.rs`
- counters
- interval reporting

---

## 14. Dependency guidance

Use stable, maintained crates only.

Recommended:
- `clap`
- `serde`
- `serde_yaml`
- `log`
- `env_logger` or `tracing` + lightweight subscriber
- `thiserror`
- `socket2`
- `ctrlc` or `signal-hook`
- `crossbeam-channel` if channels are needed
- `libftd2xx` or chosen FTDI backend crate

Avoid heavy dependencies unless justified.

---

## 15. Build and release profile requirements

Provide a `Cargo.toml` with:
- required dependencies
- release profile suitable for Raspberry Pi deployment

Recommended release profile:
```toml
[profile.release]
lto = "fat"
codegen-units = 1
panic = "abort"
opt-level = 3
strip = true
```

Do not use `opt-level = "z"` by default unless binary size is more important than timing/performance.

---

## 16. Testing requirements

Include tests where practical.

At minimum:
- Art-Net packet parsing tests
- config parsing and validation tests
- universe-to-output mapping tests

If architecture allows:
- mock DMX backend tests for output logic

The parser and config validator should be testable without FTDI hardware.

---

## 17. Implementation constraints

The coding agent must follow these rules:

- no unnecessary heap allocation in the packet hot path
- no `unwrap()` or `expect()` in runtime-critical code paths unless provably safe
- malformed network input must never crash the process
- prefer fixed-size buffers for DMX data
- avoid overengineering
- keep code readable and modular
- add comments only where they help explain protocol or hardware behavior

---

## 18. Deliverables

Produce:

1. `Cargo.toml`
2. Full Rust source code
3. Build instructions for:
   - native build on Raspberry Pi OS
   - optional cross-compilation from Linux host
4. brief run instructions
5. example YAML config

---

## 19. Suggested implementation approach

Preferred practical design:

- Parse CLI and config
- Enumerate/open FT4232H device
- Create one shared state object per active output
- Start one DMX thread per active output
- Start UDP receiver thread
- Parse Art-Net packets directly from a reusable receive buffer
- Update mapped output’s latest frame buffer in place
- Emit stats every 5 seconds
- Handle shutdown via atomic flag + signal handler

This should be implemented with a strong preference for simplicity, reliability, and low runtime overhead.

---

