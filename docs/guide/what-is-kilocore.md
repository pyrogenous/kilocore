# What is Kilocore?

Kilocore is a Minecraft: Java Edition server written from scratch in Rust. It does not reuse Mojang's server code: it speaks the network protocol directly and implements the game step by step.

The goal is to use as little CPU and memory as possible:

- **Low memory:** an idle server in about 5 to 6 MiB of RAM, with no garbage collector.
- **Low CPU:** idle CPU near 0%, thousands of requests per second on a single core.
- **Fast startup:** accepting connections in under 25 ms from a cold start.
- **Single binary:** one self-contained executable of a few MiB, with no runtime to install.
- **Predictable latency:** no GC pauses; asynchronous I/O on Tokio.
- **Measured progress:** every milestone ships with benchmarks that check the goals above.

## Current state

The server answers the server list ping (MOTD, player count, icon) and logs players in, with online-mode authentication, encryption and compression. Players on 26.1 to 26.3 then join a flat world they can walk around in. They do not see each other yet, and nothing is saved. See [Milestones](./milestones).

## Supported versions

Clients from **26.1 to 26.3** (protocols 775 to 777) can join the world. Clients from **1.20.5** (protocol 766) can log in but are then disconnected with a message; older clients get an "Outdated client" message. The server list ping works for every version, including pre-1.7 clients.
