# Milestones

Kilocore is built in milestones, each with benchmarks that check the footprint goals.

| # | Milestone | Scope | Status |
|---|---|---|---|
| M1 | Server list ping | TCP accept, handshake decode, status response and ping/pong, legacy 0xFE ping, MOTD with colors and gradients, 64×64 server icon, benchmark suite with PDF reports, self-update | ✅ Done |
| M2 | Login | Login Start, online-mode authentication, encryption (AES/CFB8), compression, configuration phase | ✅ Done |
| M3 | World | Registry data, finish configuration, join game, chunk generation and sending, player movement, keep-alive | ⏳ Next |
| M4 | Many players | Player list, entity tracking, chat, broadcasts, scaling to many concurrent players at low CPU | 📋 Planned |
| M5 | Persistence | Saving and loading worlds and player data | 📋 Planned |
