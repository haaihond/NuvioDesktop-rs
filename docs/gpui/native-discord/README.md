# Native Discord Rich Presence

Turn on **Settings → Advanced → Discord → Discord Rich Presence** for each
profile that should share playback. The switch defaults to off. Profiles that
enabled the older switch need to opt in again because it promised to hide titles.

Once the player shows a frame for a recognized public catalog title, Discord
gets the movie or series title, a public poster when available, and the episode
number and name when known. The app supplies both the activity name and details
so clients that ignore custom names can still show the title.

Discord receives the public catalog poster URL when it fits the 300-character
limit. If the poster is missing, private, authenticated or too long, Discord
can fetch artwork from images.metahub.space using the title’s public IMDb ID.
The fallback applies only to eligible Discord playback.

Discord advances the timer using a start time and, once the duration is known,
an end time. Seeking or resuming updates the timer. Pausing keeps the title
and poster, adds “Paused” and removes the timer. If Discord rejects the rich
activity, the app retries once without the custom name and artwork.

The desktop app uses the explicit mode of `nuvio-discord`. It shares no browsing
or idle activity, local files, downloads, private server playback, provider
details or stream URLs. It clears the activity on stop, end, player failure,
navigation, opt-out, profile change, sign-out or shutdown. On Linux the worker
checks the connected peer's user ID with `SO_PEERCRED` before the handshake.

## Verification

Run the following from the repository root with both pinned Rust toolchains
and the [desktop prerequisites](../../../apps/desktop-gpui/README.md#run).

```sh
cargo test --locked -p nuvio-discord
cd apps/desktop-gpui
cargo test --locked --bin nuvio-gpui desktop::discord::
```

These tests inspect the activity payloads, local IPC frames and profile
preference using simulated playback and a test pipe. They do not require a
signed-in Discord client. The optional offscreen fixture
`real_desktop_discord_profile_consent_advanced_route` exercises the switch
with a disposable profile.
