#!/usr/bin/env python3
"""Art-Net reception probe.

Binds 0.0.0.0:6454 and reports, for every Art-Net packet, the address it was
actually delivered to. That destination is what decides how artnet2dmx must
bind: a socket bound to one address only ever receives datagrams addressed to
exactly that address.

Run it on the target machine, with the real controller sending, then stop it
with Ctrl-C to get a verdict.

    python3 tools/artnet-probe.py

No dependencies. Needs the DMX port free, so stop artnet2dmx first.
"""

import argparse
import socket
import struct
import sys
import time

ARTNET_ID = b"Art-Net\0"
ARTNET_PORT = 6454
LIMITED_BROADCAST = "255.255.255.255"

OPCODES = {
    0x2000: "ArtPoll",
    0x2100: "ArtPollReply",
    0x5000: "ArtDmx",
    0x5200: "ArtSync",
    0x6000: "ArtAddress",
    0x7000: "ArtInput",
    0x8000: "ArtTodRequest",
}


def enable_destination_reporting(sock):
    """Asks the kernel for the destination address of each datagram.

    Linux and BSD spell this differently; returns the (level, type) pair the
    ancillary data will arrive under, or None if neither is available.
    """
    for name, default in (("IP_PKTINFO", 8), ("IP_RECVDSTADDR", 7)):
        option = getattr(socket, name, default)
        try:
            sock.setsockopt(socket.IPPROTO_IP, option, 1)
            return name, option
        except OSError:
            continue
    return None, None


def destination_from(ancdata, option_name, option):
    for level, kind, payload in ancdata:
        if level != socket.IPPROTO_IP or kind != option:
            continue
        if option_name == "IP_PKTINFO":
            # struct in_pktinfo { int ifindex; struct in_addr spec_dst, addr; }
            if len(payload) >= 12:
                return socket.inet_ntoa(payload[8:12])
        elif len(payload) >= 4:
            return socket.inet_ntoa(payload[:4])
    return None


def local_address_towards(peer_ip, cache):
    """The local address the kernel would use to reach `peer_ip`.

    Used to tell a unicast destination apart from a broadcast one without
    pulling in a dependency to enumerate interfaces.
    """
    if peer_ip not in cache:
        probe = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        try:
            probe.connect((peer_ip, 9))
            cache[peer_ip] = probe.getsockname()[0]
        except OSError:
            cache[peer_ip] = None
        finally:
            probe.close()
    return cache[peer_ip]


def classify(destination, local_addresses):
    if destination is None:
        return "unknown"
    if destination == LIMITED_BROADCAST:
        return "limited broadcast"
    if destination in local_addresses:
        return "unicast"
    return "broadcast"


def parse(packet):
    """Returns (opcode name, universe or None), or None if not Art-Net."""
    if len(packet) < 12 or packet[0:8] != ARTNET_ID:
        return None
    opcode = struct.unpack_from("<H", packet, 8)[0]
    name = OPCODES.get(opcode, "opcode 0x%04X" % opcode)
    universe = None
    if opcode == 0x5000 and len(packet) >= 18:
        universe = ((packet[15] & 0x7F) << 8) | packet[14]
    return name, universe


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=ARTNET_PORT)
    parser.add_argument(
        "--summary-every",
        type=float,
        default=10.0,
        metavar="SECONDS",
        help="how often to reprint the running table (default: 10)",
    )
    args = parser.parse_args()

    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
    option_name, option = enable_destination_reporting(sock)
    if option is None:
        print("warning: this platform will not report destination addresses; "
              "every destination will show as unknown", file=sys.stderr)
    try:
        sock.bind(("0.0.0.0", args.port))
    except OSError as e:
        sys.exit("cannot bind 0.0.0.0:%d (%s). Is artnet2dmx still running?"
                 % (args.port, e))

    print("listening on 0.0.0.0:%d - this binding receives unicast AND "
          "broadcast, so it sees everything a controller can send." % args.port)
    print("Send from your controller, then stop with Ctrl-C for a verdict.\n")

    flows = {}
    local_addresses = set()
    address_cache = {}
    non_artnet = 0
    next_summary = time.monotonic() + args.summary_every

    try:
        while True:
            try:
                packet, ancdata, _, source = sock.recvmsg(2048, socket.CMSG_SPACE(64))
            except socket.timeout:
                continue

            source_ip = source[0]
            local = local_address_towards(source_ip, address_cache)
            if local:
                local_addresses.add(local)

            parsed = parse(packet)
            if parsed is None:
                non_artnet += 1
                continue

            name, universe = parsed
            destination = destination_from(ancdata, option_name, option)
            key = (source_ip, destination, name, universe)

            if key not in flows:
                flows[key] = 0
                print("new: %-12s from %-15s to %-15s (%s)%s"
                      % (name, source_ip, destination or "?",
                         classify(destination, local_addresses),
                         "" if universe is None else "  universe %d" % universe))
            flows[key] += 1

            now = time.monotonic()
            if now >= next_summary:
                report(flows, local_addresses, non_artnet, final=False)
                next_summary = now + args.summary_every
    except KeyboardInterrupt:
        print()
        report(flows, local_addresses, non_artnet, final=True)


def report(flows, local_addresses, non_artnet, final):
    print("\n%s" % ("=== verdict ===" if final else "--- so far ---"))
    if not flows:
        print("no Art-Net received. Check the controller, the cabling and "
              "that both ends are on the same subnet.")
        return

    print("%-13s %-15s %-15s %-18s %8s"
          % ("PACKET", "FROM", "TO", "DELIVERED AS", "COUNT"))
    for (source_ip, destination, name, universe), count in sorted(
            flows.items(), key=lambda kv: -kv[1]):
        label = name if universe is None else "%s u%d" % (name, universe)
        print("%-13s %-15s %-15s %-18s %8d"
              % (label, source_ip, destination or "?",
                 classify(destination, local_addresses), count))
    if non_artnet:
        print("\nplus %d non-Art-Net datagram(s) on this port" % non_artnet)

    if not final:
        return

    kinds = {}
    for (_, destination, name, _), count in flows.items():
        if name in ("ArtPoll", "ArtDmx"):
            kinds.setdefault(name, set()).add(classify(destination, local_addresses))

    print("\nWhat this means for --bind:")
    dmx = kinds.get("ArtDmx", set())
    poll = kinds.get("ArtPoll", set())

    if not dmx:
        print("  - no ArtDmx seen, so nothing can be concluded about data "
              "delivery. Put the controller in output mode and rerun.")
    elif "unicast" in dmx:
        print("  - ArtDmx arrives UNICAST. Binding to a broadcast address "
              "would drop it. Bind 0.0.0.0.")
    else:
        print("  - ArtDmx arrives only as broadcast from this controller, but "
              "another one may unicast. 0.0.0.0 covers both.")

    if poll and "unicast" not in poll:
        print("  - ArtPoll arrives as broadcast, so a socket bound to this "
              "machine's own address would never see it.")

    print("  - 0.0.0.0 receives every destination listed above; it is the "
          "only binding that does.")


if __name__ == "__main__":
    main()
