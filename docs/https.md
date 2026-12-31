<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Serving the console over HTTPS

A proxy in front of the console ends TLS. The console serves plain HTTP and
has no TLS setting of its own. No specification governs the choice of proxy:
our own design.

## With Docker: the Caddy overlay

Download `compose.caddy.yaml` and `Caddyfile` from the release beside
`compose.yaml` and `secrets.sh`, make the secrets for the HTTPS addresses, and
start both files:

```sh
bash secrets.sh --https
docker compose -f compose.yaml -f compose.caddy.yaml --profile family up --wait
```

The console is then at `https://localhost/`. Caddy signs for localhost with a
CA of its own, which your browser does not know. Export its certificate to
trust it:

```sh
docker compose -f compose.yaml -f compose.caddy.yaml \
  cp caddy:/data/caddy/pki/authorities/local/root.crt caddy-root.crt
```

For a public name, put these lines in a `.env` file beside the files. Caddy
then obtains the certificate and renews it. The name has to resolve to the
machine, and ports 80 and 443 have to be reachable from the internet. People
who sign in also reach port 8443.

```sh
FERROTASK_HOST=task.example.org
FERROTASK_BIND_HOST=0.0.0.0
```

The example Keycloak and its invented user are served on localhost alone.
Under a public name you connect FerroSMART to your own identity provider,
name the host to the script too
(`FERROTASK_HOST=task.example.org bash secrets.sh --https`), and the
quickstart's demonstration stays out.

What the overlay sets:

- **Ports.** Caddy publishes 80, 443 and 8443, and no other service publishes
  a port. The others listen inside Caddy's network namespace.
- **Paths.** `/ferrotask`, `/cds-services` and
  `/.well-known/smart-configuration` go to the server, `/smart` to
  FerroSMART and everything else to the console. The server's health routes
  stay inside. FerroSMART's own console, which draws the pages a person
  decides on, is at port 8443.
- **Forwarded headers.** Caddy replaces the `X-Forwarded-*` headers a client
  sends with its own. FerroSMART and both consoles believe them from
  `127.0.0.1` alone.
- **Cookies.** The cookies of both consoles are `Secure`.
- **Trust.** The services verify FerroSMART's address against the public
  roots, the quickstart's development CA and, on localhost, Caddy's own CA.
  They check no revocation, as in the plain quickstart.
- **The log.** Caddy writes no access log and no line of a failed request,
  because both name an address, and an address can name a record.

## With another proxy

An nginx, a load balancer or a Kubernetes ingress in front of the console has
to do the same:

- End TLS, and send `http` on to `https`.
- Pass the `Host` header on unchanged. The console refuses a host that is
  not the one of `APP_URL`.
- Set `X-Forwarded-For` and `X-Forwarded-Proto`, and drop what the client
  sent under those names. The console reads no other
  forwarded header.
- Be the only way in. The hop behind the proxy is plain HTTP and carries
  session cookies.
- Keep the address of a request out of its log.

Then name the proxy in the console's file, by its address or its network:

```toml
[server]
trusted_proxies = ["10.0.0.5"]
```

The list is empty by default, and a forwarded header from any other address is
ignored. Without the entry the console takes every request for plain `http`,
and a refused form does not go back to its own page. Never name a network
that clients are in: whoever is in the list can claim any address.
