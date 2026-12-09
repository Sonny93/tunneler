# Business rules

Short list of the rules the code enforces. Update it in the same change as the code.

## devslot links

- A link is confirmed in the window, naming the host and the instance (or its hash), before any SSH connection, unless its host is trusted. Trust is opt-in, per host: the checkbox "Open the links to `host` without asking" is never checked by default and follows the one-second activation delay.
- The daemon decides: `devslot.open_link` checks that the host is in the `ssh_config`, that it is trusted, the limit and the listen address. The trusted hosts are stored apart from the settings (key `devslot_trusted_hosts`) and change only through trust and untrust, so saving the settings can never bring back a revoked host.
- A trusted host opens at most 3 links per 60 seconds (failed attempts count). Beyond that, and when the default listen address is not loopback, the modal appears with the reason and without the checkbox.
- A link opened without asking never deletes a saved stale tunnel (it stays in the review list).
- "Stop and remove" deletes only the tunnels this link created, saved or not, ready or not; the ones that already existed stay.
- A trusted host that is no longer in the `ssh_config` gets the "unknown host" explanation, with no connection.
- Two forms: `tunneler://devslot/<host>/<instance>` (full name) and `tunneler://ds/<host>/<code>` (hexadecimal end of the name, 4 to 16 characters `0-9a-f`, after the last `-`).
- A short link opens an instance only when exactly one instance of the host has a name ending with `-<code>`. None is a not-found error. Several is an ambiguity error naming them. Tunneler never picks one.
- The scheme and the authority are case-insensitive. The segments are percent-decoded once. A query, a fragment, a user, a port or a different number of segments makes the link invalid.
