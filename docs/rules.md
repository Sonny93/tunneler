# Business rules

Short list of the rules the code enforces. Update it in the same change as the code.

## devslot links

- A link is always confirmed in the window, naming the host and the instance (or its hash), before any SSH connection.
- Two forms: `tunneler://devslot/<host>/<instance>` (full name) and `tunneler://ds/<host>/<code>` (hexadecimal end of the name, 4 to 16 characters `0-9a-f`, after the last `-`).
- A short link opens an instance only when exactly one instance of the host has a name ending with `-<code>`. None is a not-found error. Several is an ambiguity error naming them. Tunneler never picks one.
- The scheme and the authority are case-insensitive. The segments are percent-decoded once. A query, a fragment, a user, a port or a different number of segments makes the link invalid.
