# Login and online mode

Clients from 1.20.5 (protocol 766) onward can log in. The steps:

1. **Login Start**: the client sends its name. Names must be 1 to 16 printable ASCII characters.
2. **Encryption** (online mode only): the server sends its RSA public key and a random verify token, the client answers with a shared secret encrypted with that key, and from then on both directions are encrypted with AES-128/CFB8.
3. **Authentication** (online mode only): the server asks Mojang's session server whether this account joined with that secret. Only genuine accounts pass.
4. **Compression**: if `compression_threshold` is not `-1`, packets of at least that many bytes are zlib-compressed.
5. **Login Success**, then the **configuration** phase: the server sends its brand, the enabled feature flags and the data packs it knows, and the client answers with its settings and known packs.
6. Because world loading is the next milestone, the player is then disconnected with `disconnect_message`.

## Online and offline mode

```toml
[login]
online_mode = true
```

**Online mode** (the default) only lets in players with a paid account, and gives them their real UUID and skin. The RSA key is generated on the first login (a few milliseconds), so an idle server never pays for it.

**Offline mode** skips encryption and authentication: anyone can join with any name. Each player's UUID is derived from their name, as vanilla does (`OfflinePlayer:<name>`). Use it only behind a proxy that authenticates players, or on a private network.

::: warning
In offline mode anyone can join as any player name. Do not expose an offline-mode server to the internet unless a proxy in front of it handles authentication.
:::

## Messages players may see

| Message | Cause |
|---|---|
| Outdated client! Please use 1.20.5 or newer. | Client older than 1.20.5. |
| Invalid player name. | Name too long or with unsupported characters. |
| Failed to verify username! | The session server does not know this login: not a genuine account, or the client could not reach Mojang. |
| Authentication servers are down. Please try again later, sorry! | The session server could not be reached. |
