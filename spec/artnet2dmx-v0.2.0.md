Implementation Specification: artnet2dmx V0.2.0 Update
1. Objective and Scope
Update the existing artnet2dmx Rust CLI application to version V0.2.0. This update focuses entirely on configuration flexibility, network binding logic, and statistics reporting.
🛑 CRITICAL CONSTRAINTS (DO NOT TOUCH)
DMX Implementation: Do NOT modify DMX timing, framing, FTDI hardware interaction, or backend logic. It is working perfectly.
Art-Net Protocol: Do NOT modify Art-Net packet parsing, opcodes, or binary payload processing. It is working perfectly.
Your scope is restricted to:
config.rs (configuration schema and defaults)
main.rs (CLI parsing and startup wiring)
stats.rs / main loop (stats reporting interval)
Network initialization logic (UDP socket binding and broadcast calculation).
2. Configuration & CLI Additions
Update the clap CLI parser and serde YAML configuration to support the following new parameters.
2.1 Stats Display Interval
CLI: --stats-interval / -s
YAML: stats_interval_sec
Type: Integer (seconds)
Default: 5
Behavior: Replaces the hardcoded 5-second interval in the statistics reporting thread/loop.
2.2 Network Advertising Address
CLI: --advertise <IP> / -a
YAML: advertise
Type: IPv4 Address string
Default: The detected local IP address of the machine.
Behavior: This is the IP address that the node advertises when sending an ArtPollReply. It decouples the advertised IP from the bind IP.
2.3 Subnet Mask
CLI: --mask <MASK> / -m
YAML: mask
Type: IPv4 Address string
Default: 0.0.0.255 (acting as a wildcard/host mask)
Behavior: Used strictly to calculate the default broadcast address for socket binding if no explicit bind address is provided.
3. Updated Network Binding Logic
Rewrite the default UDP binding behavior in main.rs / startup logic to follow these exact rules:
Explicit Bind: If the user provides a --bind argument (or bind in YAML), bind exactly to that IP address (as in V1.0).
Dynamic Broadcast Bind (Default): If bind is NOT provided:
Detect the local IPv4 address (e.g., 192.168.1.1).
Parse the configured mask (default 0.0.0.255).
Calculate the broadcast IP address using a bitwise OR between the local IP and the mask.
Example: 192.168.1.1 OR 0.0.0.255 = 192.168.1.255.
Bind the UDP socket to the calculated broadcast IP (192.168.1.255:6454).
Fallback: If auto-detection of the local IP fails, safely fallback to binding to 0.0.0.0:6454 and log a warning.
4. Updated YAML Schema
The configuration parser must now accept and validate the following schema. Ensure backward compatibility with existing V1.0 configs (make the new fields optional).
YAML
# New V0.2.0 parameters
stats_interval_sec: 5
advertise: "192.168.1.50"
mask: "0.0.0.255"

# Existing parameters
bind: "192.168.1.255" # Now optional, defaults to calculated broadcast
refresh_hz: 40
frame_timeout_ms: 0
timeout_behavior: "hold"
mappings:
  - universe: 0
    output_channel: 0
  - universe: 1
    output_channel: 1
5. Execution Instructions for the Agent
Update config.rs: Add stats_interval_sec, advertise, and mask to the config structs. Implement default generation for these new fields.
Update main.rs:
Add the new arguments to the clap struct.
Implement the IPv4 bitwise math to calculate the broadcast address using the local IP and the mask.
Pass the configured advertise IP into the Art-Net subsystem so it is used for ArtPollReply construction.
Update Stats Loop: Route the stats_interval_sec value to the stats thread/ticker so the interval is dynamic.
Validation: Ensure that the bitwise logic correctly handles the 0.0.0.255 default string to produce standard /24 broadcast addresses. (e.g., [192, 168, 1, 50] | [0, 0, 0, 255] = [192, 168, 1, 255]).
Output: Provide only the updated files (src/main.rs, src/config.rs, and the entry point for the stats loop). Do not print out the unchanged DMX or Art-Net modules.