# Deploying the Reeve planner server

This is the reference deployment: one Docker Compose stack (`docker-compose.yml`) with PostgreSQL and the server, built
from this repository or run from the image every push to `main` publishes (`ghcr.io/mindful-stack/reeve:<sha>`). An
operator's own production setup (hosts, users, secrets, a deploy job) lives outside this repository.

1. Copy `reeve.example.toml` to `reeve.toml` in the repository root (next to `docker-compose.yml`; compose mounts `./reeve.toml`, and Docker creates a directory of that name if the file is missing).
2. Set the database and bind address. The same file name needs different values depending on how the server runs, so one `reeve.toml` cannot serve both:
   - `mise run run` (server on the host, Postgres published on 127.0.0.1:5433):
     `database_url = "postgres://reeve:reeve@127.0.0.1:5433/reeve"`
   - `docker compose up` (server inside the compose network):
     `database_url = "postgres://reeve:reeve@postgres:5432/reeve"` and `bind = "0.0.0.0:7474"`

   Without an `[oidc]` section `public_url` may be left out: it defaults to `http://<bind>`, or to `http://127.0.0.1:<port>` for a `0.0.0.0` or `::` bind. Browser sign-in needs it set (next section).
3. Start the stack: `docker compose up -d`. The API is published on `127.0.0.1:7474` only; put a TLS reverse proxy in front of it for anything beyond localhost.
4. Issue the first token. `--email` must be allowed by the config (`allowed_domains` or `allowed_emails`; `reeve.example.toml` allows only `example.com`):
   `docker compose exec server reeve-server token-issue --email you@your-domain --kind interactive`
5. On a developer machine, keep the token out of the process list:
   `echo "<token>" | reeve auth set-token --url http://localhost:7474 --token-stdin`

The container image carries the web client (built in its own Node stage). A server built on the host embeds whatever `web/build` holds when it is compiled: run `mise run web` (Node 22 or later) before `cargo build`, or every page answers `503 client not built`.

## Subscribe to releases

If you deploy the published image from a repository of your own (a pin bumped by a reviewed pull request, say), you
can have every release start a workflow there within minutes of the image being published. Then nothing has to poll
on a schedule, which GitHub may start hours late.

**To subscribe:**

1. **Install the [reeve-releases](https://github.com/apps/reeve-releases) GitHub App** on your deploy repository,
   choosing *Only select repositories* and selecting just that one. The App asks for one permission, **Actions: read
   and write**, so all it can do there is start, re-run and cancel workflows. It can't read your code or secrets, push,
   or open pull requests. Uninstalling it unsubscribes you.
2. **Add `.github/workflows/reeve-release.yml`** on the repository's default branch. It must accept `workflow_dispatch`
   with two string inputs, `commit` and `digest`. GitHub refuses a dispatch whose inputs the workflow doesn't declare.

```yaml
name: reeve-release
on:
  workflow_dispatch:
    inputs:
      commit: { description: "The Reeve commit just published (40 hex characters)", required: false, default: "" }
      digest: { description: "Its image digest (sha256:…)", required: false, default: "" }
permissions: { contents: read }
jobs:
  bump:
    runs-on: ubuntu-24.04
    steps:
      # Treat the inputs as claims: pass them through env (never ${{ inputs.* }} inside run:) and check them against
      # the registry before acting on them.
      - name: the release is real
        env: { COMMIT: "${{ inputs.commit }}", DIGEST: "${{ inputs.digest }}" }
        run: |
          [[ $COMMIT =~ ^[0-9a-f]{40}$ && $DIGEST =~ ^sha256:[0-9a-f]{64}$ ]] || { echo "::error::malformed inputs"; exit 1; }
          got=$(docker buildx imagetools inspect "ghcr.io/mindful-stack/reeve:$COMMIT" --format '{{.Manifest.Digest}}')
          [ "$got" = "$DIGEST" ] || { echo "::error::the published image for $COMMIT is $got, not $DIGEST"; exit 1; }
      # ...then propose your own change: bump your pin to ghcr.io/mindful-stack/reeve@$DIGEST in a pull request.
```

The release workflow's `notify` job runs after every successful publish on `main`. It starts `reeve-release.yml` on
the default branch of every repository where the App is installed. A repository without the file is skipped, and so is
one that refuses the dispatch. This repository's run logs are public, so they show only counts and HTTP statuses, never
a repository's name; check delivery in your own repository's Actions tab. The dispatch is best effort: a release
that fails to reach you is not retried, so keep a daily check of your own as a fallback.

Not every commit on `main` gets an image. While one release run builds a new CLI version, GitHub keeps only one more
run for that version waiting and cancels any earlier waiting one, and which run it keeps depends on when each reached
the queue, not on commit order, so the newest commit's run can be the one cancelled. A cancelled run shows as
"cancelled" in the Actions tab and publishes nothing. Maintainers re-run it by hand (**Re-run all jobs**): it waits
for the lock, finds the bundle already published, and publishes that commit's image and its notification.

**Running the App (maintainers and forks).** The `notify` job reads two repository secrets: `RELEASE_APP_ID` (the
App's ID or client ID) and `RELEASE_APP_PRIVATE_KEY` (a private key generated in the App's settings, the whole PEM
file). With neither set it does nothing, which is how a fork starts. For a fork with subscribers of its own, create a
GitHub App with no webhook, the single repository permission *Actions: read and write*, and *Any account* allowed to
install it, then set the two secrets. The job makes a JSON Web Token from the key, asks GitHub for a one-hour,
Actions-only token per installation, and dispatches to at most 100 repositories per release (`RELEASE_DISPATCH_MAX`),
so a stranger installing the App on many repositories can't stall a release. Rotate the key in the App's settings:
generate a new one, update the secret, delete the old one. Subscribers are not involved.

## Google sign-in

Browser sign-in uses Google as the OpenID Connect provider. Without an `[oidc]` section the web client cannot sign anyone in, and only tokens issued with `reeve-server token-issue` work.

1. In the Google Cloud Console (APIs & Services → Credentials), create an OAuth 2.0 client ID of type **Web application**. Add the authorised redirect URI `https://<host>/auth/callback`, where `<host>` is the address people use to reach the planner.
2. Put the client's credentials in `reeve.toml`:

       [oidc]
       provider = "google"
       client_id = "1234-abc.apps.googleusercontent.com"
       client_secret = "..."

3. Set `public_url = "https://<host>"`. It is required whenever `[oidc]` is configured; the server refuses to start without it. It has no path; the redirect URI is `<public_url>/auth/callback`, so the two must match exactly. Optionally set `session_days` (how long a browser session lasts, 1 to 365; default 30). Who may sign in is still decided by `allowed_domains` / `allowed_emails`, and `admins` decides who sees the users page.
4. Restart the server. An address listed in `admins` signs in at `https://<host>/`. From then on, people issue their own tokens on the **Tokens** page, and `reeve auth login --url https://<host>` opens that page and stores the interactive token pasted back into the terminal.

### Reverse proxy

The proxy must forward `/auth/*`, `/api/*`, `/cli/*` (the CLI downloads, see [CLI distribution](#cli-distribution)), `/webhooks/*` (the GitHub webhook, when configured) and `/` (the web client, every other path) to the server, over HTTPS. Session cookies are `Secure` whenever `public_url` is https, so a browser never sends them over plain HTTP: terminate TLS at the proxy and keep `public_url` on https.

The web client keeps one server-sent-events stream open per tab (`/api/v1/events`). The proxy must not buffer it, and its read timeout must be above 15 s (the server sends a keep-alive every 15 s). Serve HTTP/2 to browsers: over HTTP/1.1 a browser allows only six connections per host, and every open tab holds one. For nginx:

    location /api/v1/events {
        proxy_pass http://127.0.0.1:7474;
        proxy_http_version 1.1;
        proxy_set_header Connection "";
        proxy_buffering off;
        proxy_read_timeout 1h;
    }

    location / {
        proxy_pass http://127.0.0.1:7474;
    }

with `listen 443 ssl; http2 on;` and `client_max_body_size 11m;` in the server block. The server accepts images up to
10 MiB on `POST /api/v1/attachments` (kb/ADR-0023), and nginx refuses bodies over 1 MB by default: a proxy limit below
the server's makes a screenshot upload fail with nginx's own 413 page instead of the server's message. Caddy sets no
body limit by default. An upload's filename and idempotency key travel in its query string, so they reach the
proxy's access log; keep that log as private as the dump. Caddy's `reverse_proxy` streams server-sent events without buffering by default (no `flush_interval -1` needed) and serves HTTP/2 over TLS out of the box:

    planner.example.com {
        reverse_proxy 127.0.0.1:7474
    }

## Access

`allowed_domains`, `allowed_emails` and `admins` in `reeve.toml` are the locked floor: nobody can remove what they name from the web client. Admins add guests, domains and further admins on the **Access** page (in the account menu); those live in the database (`allowed_entries` and `admin_grants`) and the page lists them beside the floor. The server refuses to start if `admins` names no one, or names an admin that the floor's own `allowed_domains` or `allowed_emails` do not allow; blank entries are ignored. The policy is read from the database on every request, so an Access change takes effect at once, with no restart.

`reeve-server --config <reeve.toml> access-list` prints the merged lists, one line per entry with four tab-separated columns: kind (`domain`, `email` or `admin`), value, source (`reeve.toml`, or who added it and when) and `not allowed` when the entry is inert. It is read-only: it never migrates, and it refuses a database at another migration.

**Restore.** The access tables are in the dump; the floor comes from the `reeve.toml` the restored server runs with. A grant the restored floor no longer allows is kept, marked `not allowed` and inert (it grants nothing), until an admin revokes it on the Access page or the floor allows it again.

**Admin recovery.** When every admin is unusable (disabled, or no longer able to sign in), add a fresh Google identity to both `allowed_emails` and `admins` in `reeve.toml` and restart the server. That person signs in as admin and re-enables the others. A configured admin can be disabled only on the host, with `reeve-server user-disable`.

## Rate-limit browser sign-in at the reverse proxy

`/auth/login` is unauthenticated, and each call holds a pending sign-in in memory for ten minutes. The server keeps at most 1 000 of them and, when full, refuses new sign-ins with a 503 page ("too many sign-ins in progress, try again in a minute") rather than evicting one already in progress. Rate-limit `/auth/login` per client IP at the proxy so one client cannot fill it; for nginx, 10 requests a minute per IP:

    # in the http block
    limit_req_zone $binary_remote_addr zone=reeve_login:10m rate=10r/m;

    # in the server block, before the general proxy location
    location = /auth/login {
        limit_req zone=reeve_login burst=5 nodelay;
        proxy_pass http://127.0.0.1:7474;
    }

## MCP sign-in at the reverse proxy

With `[mcp] enabled = true` the server answers, without a caller, two documents which an MCP client reads to find where to sign in, and the two sign-in routes they name (kb/ADR-0029 R2, R11). The documents:

- `GET /.well-known/oauth-protected-resource/mcp`
- `GET /.well-known/oauth-authorization-server`

The proxy must forward both to the server. `location /` does; a proxy or CDN that answers `/.well-known/` itself (for certificate challenges) must still pass these two on. Under `/oauth/` the server answers `/oauth/authorize` and `/oauth/token` (below) and, when `dynamic_registration` is on, `/oauth/register` ("Apps that register themselves"); every other path under `/.well-known/` and `/oauth/` answers 404 from the server. With `[mcp]` off, the two documents, `/oauth/authorize`, `/oauth/token` and `/oauth/register` answer 404 as well.

The addresses in the documents are built from `public_url` as the server parses it (lower-case host, no default port), without its trailing slash, followed by the path: `public_url = "https://reeve.example.com/"` gives the MCP endpoint `https://reeve.example.com/mcp`. A client compares them with the address the person typed, as text, so that is the address to give people.

The two documents send no CORS headers, so a cross-origin client running in a browser page cannot read them; the supported clients fetch them from their servers.

A provider's servers, not the person's browser, fetch the two documents and call `/oauth/token` (and `/mcp`). A CDN, bot filter or firewall in front of the proxy must not block the provider's published egress addresses on those routes: a challenge page or a refusal there fails the connect with no message the person can act on. For Claude, Anthropic publishes the range its servers call from; allow it.

Limit both documents at the proxy. A chat provider's users all arrive from a few shared addresses (Claude's from `160.79.104.0/21`), so the limit is per address but sized for many people behind one; the documents are small and the same for everyone. For nginx, five requests a second per address:

    # in the http block
    limit_req_zone $binary_remote_addr zone=reeve_oauth_meta:10m rate=5r/s;

    # in the server block, before the general proxy location
    location /.well-known/oauth- {
        limit_req zone=reeve_oauth_meta burst=20 nodelay;
        limit_req_status 429;
        proxy_pass http://127.0.0.1:7474;
    }

When a CDN or another proxy sits in front of this one, `$binary_remote_addr` is that proxy's address and every caller shares one limit. Make nginx use the real client address first (`set_real_ip_from <the CDN's ranges>;` and `real_ip_header X-Forwarded-For;`, module `ngx_http_realip_module`), or key the zone on the header your CDN sets. The same holds for every limit in this section.

### The authorize route

`GET /oauth/authorize` is where an app sends a person's browser to connect. It answers without a caller, and each accepted request is held in memory for ten minutes; the server keeps at most 1 000. When it is full it drops the oldest request nobody has opened, and only when every request has been opened does it answer the app `temporarily_unavailable`. (Pending sign-ins, `/auth/login`, refuse instead of dropping: there every entry is a person halfway through signing in. Here an anonymous caller can open requests without end, since an app's client id and redirect address are public, so the ones nobody is looking at are the ones to give up.) A flood of requests can therefore cost a person a second Connect, never a request they are looking at. That holds for apps with a metadata document. With `dynamic_registration` on ("Apps that register themselves", below), a flood of registrations can drop the never-used registration of a request whose approval page a person has open; that approval then fails, and the person connects again. Each request for an app the instance lists also makes the server fetch that app's metadata document (an app that registered itself has none, and causes no fetch). A restart of the server loses the requests it holds: a person who was on the approval page connects again from the app.

Limit it per client address, as `/auth/login` is: here the caller is a person's own browser, not a provider's shared address. For nginx, 10 requests a minute per address:

    # in the http block
    limit_req_zone $binary_remote_addr zone=reeve_authorize:10m rate=10r/m;

    # in the server block, before the general proxy location
    location = /oauth/authorize {
        limit_req zone=reeve_authorize burst=5 nodelay;
        limit_req_status 429;
        proxy_pass http://127.0.0.1:7474;
    }

The approval page, `/connect`, is a page of the web client and needs no rule of its own.

### The token route

`POST /oauth/token` is called by the app's servers, not by a person's browser: every Claude user's requests arrive from the same few addresses (`160.79.104.0/21`), once to connect and about once an hour per connected person to refresh. Limit it per address at a rate sized for many people behind one, as the two documents are. For nginx, five requests a second per address:

    # in the http block
    limit_req_zone $binary_remote_addr zone=reeve_oauth_token:10m rate=5r/s;

    # in the server block, before the general proxy location
    location = /oauth/token {
        limit_req zone=reeve_oauth_token burst=20 nodelay;
        limit_req_status 429;
        proxy_pass http://127.0.0.1:7474;
    }

The route reads at most 16 KiB, answers within one database transaction and makes no outbound request (Claude waits ten seconds for it). A refresh token works once: if an answer is lost on the way, or an app sends two refreshes at once, the next attempt with the old token revokes the connection and the person connects again. Each such case is a `connection_revoked` entry with reason `refresh_token_reused` in the activity log, and a `warn` line `token request refused`, which never holds a code, a token or anything else the caller sent.

A person who connected an app can list and revoke their connections (kb/ADR-0029 R9; "Seeing and cutting connections" below). Before turning `[mcp]` on in production, work through "Turning it on" at the end of this section.

### The MCP route

`/mcp` is where a connected app calls the tools. `location /` forwards it; give it a location of its own that does not buffer, so that a tool which later streams its answer is not held back by the proxy (today every answer is one JSON object, and buffering costs nothing). For nginx:

    location = /mcp {
        proxy_pass http://127.0.0.1:7474;
        proxy_buffering off;
    }

### Which apps may connect

An app (an MCP client) is known by the https address of a metadata document it publishes; that address is its client id. Or it registers itself, below. Two lists in `[mcp]` decide which apps with a metadata document can connect, and both are empty by default, which means none (an app that registers itself needs only its redirect address in the second list, and the setting described below):

- `client_hosts`: the hosts such a document may be fetched from, compared exactly (`claude.ai`, not `*.claude.ai`).
- `redirect_uris`: the https addresses an app may be sent back to once a person has answered, compared exactly. An app is refused unless its redirect address is in this list and in its own document.

An app must be able to connect as a public client: it signs in with PKCE and does not authenticate itself to the server. Its document must say so: `none` among its `token_endpoint_auth_methods_supported` when it publishes that list; otherwise `token_endpoint_auth_method` `none` or absent. Claude and ChatGPT both publish such documents; their values are in "Turning it on". OpenAI documents that ChatGPT uses this stable client id and redirect address only when the server tells it which server answered (`iss`, RFC 9207), which Reeve does.

An app with a metadata document whose host or redirect address is not listed is refused without any request leaving the server. For a listed one the server fetches the document itself at each connect, over HTTPS on port 443, directly from the listed host: it must be able to reach those hosts, and it does not use an HTTP proxy for this (`HTTPS_PROXY` is ignored). It follows no redirect, reads at most 64 KiB within 5 seconds, refuses a host that resolves to any address that is not public, and fetches at most four documents at once. A refusal is one `warn` line, `mcp client refused`, with the app's host and the reason.

#### Apps that cannot connect yet

Apps that need a client id and secret created for them cannot connect. Apps that register themselves dynamically (many other hosted assistants) can connect when `dynamic_registration` is on and their redirect address is in `redirect_uris`; without both they cannot ("Apps that register themselves", below). Apps that redirect to the person's own machine or to an address made for each installation (editors and command-line tools) cannot connect either way, since such an address cannot be listed; they are meant to use the `reeve` command line instead.

### Apps that register themselves

Some hosted apps publish no metadata document. They ask the server for a client id instead (OAuth 2.0 Dynamic Client Registration, RFC 7591), at `POST /oauth/register`. That is off by default: the route answers 404, the authorization server document does not name it, and a client id the server once gave out is refused ("This app is not enabled …. Ask an admin."). Turn it on with `dynamic_registration = true` in `[mcp]`; it needs at least one entry in `redirect_uris`, and the server refuses to start without one.

An app can register only redirect addresses that are in `redirect_uris`, compared exactly; `client_hosts` plays no part for such an app. With registration on, `client_hosts` therefore no longer limits who can start a connect to a listed address: anyone can register a client for it. So list only a provider's own callback address, never an address on a host where others can receive what is sent there (a host that serves its users' pages, or one with an open redirect).

Everything else an app says when it registers is its own claim, its name included. The approval page therefore names it by the host of its redirect address ("… wants to connect"), shows the name as what the app calls itself, and says where the person is sent back. That host is kept with the connection: under "Connected apps", on the Users page and in `reeve auth connections` the connection is listed by it, with the name beside it; the `connection_approved` entry holds the client id (`dyn_…`), that host and the name; and each change made through the app is recorded as made through that host ("via <host>"). A `connection_revoked` entry names the app by its client id. What an app asks for beyond its name and its redirect addresses is replaced, not refused: every registration is a public client (PKCE, no secret) for the authorization code and refresh token grants, and the answer says so. An app that sends no name is called by the host of its first redirect address.

Removing an address from `redirect_uris` and restarting cuts off every app that uses it at its next connect; connections that exist run until they end or are revoked.

What is stored, in the table `registered_clients`: the client id (`dyn_` and 48 hex digits; not a secret), the name, the redirect addresses, when it was made and when a person last approved a connection for it. No secret is issued or stored. A registration nobody approved a connection for expires 24 hours after it was made; one that was used expires 90 days after its last approval, which is after every connection made with it has left the lists. At most 1 000 are stored, the used ones included. Expired ones are deleted when the next registration is made; when the table is still full the oldest never-used one is dropped (one a person is approving at that moment is passed over for the next), and only when every stored registration has been used is a request refused, with 503 and `Retry-After`. An anonymous flood can therefore cost a person who was halfway through connecting a second attempt, never a registration somebody approved before it would have been dropped. A person who has the approval page open for a registration that is dropped meanwhile cannot approve it: the request is gone when they answer, and they connect again.

An app whose registration was dropped or has expired holds a client id that no longer works. It is refused at its next connect ("This connection request was not valid"); the person removes the connector in the app and adds it again, which registers anew.

Used registrations count toward the 1 000, each for 90 days after its last approval, so the room for new ones shrinks as people connect apps; with 1 000 used ones every registration is refused until some expire. Any signed-in person can use up that room by registering and approving again and again; each approval is a `connection_approved` entry in the activity log naming them. To make room sooner, delete rows from `registered_clients`, the longest unused first, for example:

    DELETE FROM registered_clients WHERE last_used_at < now() - interval '45 days';

Connections are unaffected: each runs until it ends or is revoked. An app whose row was deleted is refused when it next starts a connect, and its person adds the connector again.

`POST /oauth/register` is called by the app's servers, as the token route is, so limit it per address at a rate sized for many people behind one. An app registers once per person who adds the connector, far less often than it refreshes. For nginx, one request a second per address:

    # in the http block
    limit_req_zone $binary_remote_addr zone=reeve_oauth_register:10m rate=1r/s;

    # in the server block, before the general proxy location
    location = /oauth/register {
        limit_req zone=reeve_oauth_register burst=10 nodelay;
        limit_req_status 429;
        client_max_body_size 16k;
        proxy_pass http://127.0.0.1:7474;
    }

The route reads at most 16 KiB, makes no outbound request and answers within one database transaction.

To find the redirect address an app wants: turn the setting on, try to connect from the app, and read the server's log. A registration for an address that is not listed is refused with `invalid_redirect_uri` and one `warn` line, `mcp client registration refused: a redirect address is not in [mcp] redirect_uris`, with `redirect_host` and `redirect_path` (never the query). Anyone who can reach the route can cause that line, with any host and path, so it says what was asked for and not who asked: before you list an address, check against the provider's own documentation that it is the provider's callback. Then add `https://<host><path>` to `redirect_uris` and restart. Any other refused registration is one `warn` line with a fixed reason, and each accepted one an `info` line, `mcp client registered`, with the client id.

### Seeing and cutting connections

A person sees the apps they connected on the Tokens page, under "Connected apps", and with `reeve auth connections`; either revokes one (`reeve auth connections revoke <id>`). An admin sees and revokes anyone's on the Users page, or with `reeve auth connections --owner <email>`. Disabling a user revokes all of theirs, and `reeve-server connections-revoke-all` (the restore procedure's step) everyone's. A revoked connection stops at its next call. Each approval and each revocation is an entry in the activity log (`connection_approved`; `connection_revoked` with its reason: `revoked`, `refresh_token_reused`, `user_disabled`, `restored`), which admins and the person it concerns can read.

**When a release adds tools.** A connection is approved for what it may do, read or read and change, not for a list of tools. A connection that may read and change can therefore use every tool that changes something, the ones a later release adds included, without its person approving again (kb/ADR-0029 R7, and the observation for GRA-901 on that record, which accepts it for the two releases named below). Two releases do that: the one that adds creating and editing epics and initiatives, and the one after it that adds adding and removing item links and web links. Each connection still ends thirty days after it was approved, so every connection that was approved before a release is gone thirty days after you deploy it.

To see which connections widen, before you deploy: `docker compose exec -T postgres psql -U reeve -d reeve -c "SELECT id, owner, client_host, client_name, approved_at, ends_at FROM connections WHERE scope = 'write' AND revoked_at IS NULL AND ends_at > now() ORDER BY owner, id"`. To cut one, an admin revokes it on the Users page or with `reeve auth connections revoke <id>` (the `id` of that list; `reeve auth connections --owner <email>` shows one person's). To have everyone approve again on the new page, end every connection with `connections-revoke-all`, as "Turning it on" describes: it logs each revocation as a `connection_revoked` entry with the reason `restored`, the only reason the command writes, and each person then connects again and chooses anew. Tell the people on the list either way: `docs/connecting-an-ai-app.md` says what a connected app can do now.

### What your privacy statement must say

Once the endpoint is on, what people read in Reeve can leave the instance through an app they connect. Your privacy statement must say so:

- What a person reads through a connected app is sent to that app's provider (for example Anthropic for Claude, OpenAI for ChatGPT), under the person's own account with that provider and that provider's terms.
- Each approval and each revocation of a connection is an entry in the activity log, which admins and the person it concerns can read, naming the app by its client id; an approval also holds the app's host and the name the app gave itself. Each change made through an app is recorded as the person's, with the app it was made through (the host of its client id, or, for an app that registered itself, the host of its redirect address); the activity feed shows it as "via <client>".
- Every activity entry about an account (a sign-in, a token issued or revoked, a connection approved or revoked, an access or admin change, an account disabled or enabled) can be read only by admins and by the person it is about. Changed 26 December 2026 ([reeve#116](https://github.com/Mindful-Stack/reeve/pull/116)): before that release every signed-in member could read them. If your statement says members can, update it and its revision date when you deploy this release.
- With a connection that may read and change, an app writes as the person: stories, epics and initiatives (a title, a description or a brief, and for a story or an initiative an owner's email address, which must be an allowed user's) and comments. What the person said to the app to have it written was first sent to that app's provider.
- A connection (the person, the app with its host and name, what it may do, when it was approved and when and why it ended) and the hashes of its tokens are stored while the connection lasts. An ended connection stays listed for thirty days. Its rows are deleted the next time the same person connects an app, once it has been ended for more than thirty days; until then they remain in the database and in backups. Activity entries are kept as the rest of the activity log is.
- A person can attach web links to an initiative, an epic or a story: a title and a web address, both free text, which can name a person or point at a page about one. Everyone signed in can read them, and so can an app a person connected, when that person reads the item through it. An app connected with read and change can also add and remove web links, and item links between items, as that person: a title or an address the person gives the app is stored here and in the activity log as described below, after it was sent to the app's provider. Each add and each removal is an entry in the activity log that holds the title and the address, and the entry stays after the web link is removed. An address with a user name or a password in its user-information part (`https://name:password@host/`) is refused. Anything else in an address is stored, a token or another secret in its path, its query or its fragment (the part after `#`) included, and so is any text in a title: it is kept by the activity entries after the web link is removed, and it is sent to the apps a person connected. The title is stored trimmed and the address in its normalised form (the host in lower case, a default port dropped, characters that need it percent-encoded). This part adds no column that holds an email address. The export an admin takes (`reeve export`, and the one `scripts/backup.sh` publishes beside each dump) lists every web link with its title and address.
- A comment written from a person's local coding agent can carry that agent's session identifier, which the person's own command line sends from inside a herdr pane. Only the comment's author can read it, in every view, the admin export included; everyone else sees only that an agent wrote the comment. Erasing a person blanks `comments.local_agent_session` on their comments, along with the rest of what the erasure covers. The database dump an operator restores from holds it, as it holds the rest of the comment.
- Comments can name people. A mention or an ask stores the email address of each person named, who must be an allowed user, and an ask keeps who answered or withdrew it and when. Everyone signed in can read them on the item, and `reeve waiting` lists the open asks that wait on a person. New columns that hold an email address: `ask_recipients.email`, `comment_mentions.email`, `asks.withdrawn_by`. Erasing a person (by hand, in the database) replaces each of these with a placeholder unique per person, because the email is part of the primary key of `ask_recipients` and `comment_mentions`, and blanks `asks.withdrawn_by`, as it blanks a comment's author.
- A closed epic keeps who closed it, by email address, and everyone signed in can read it on the epic, as the activity entry of the closing already did. New column that holds an email address: `epics.closed_by`. Erasing a person replaces it with their placeholder (`UPDATE epics SET closed_by = '<placeholder>' WHERE closed_by = '<email>'`) and never blanks it: a closing is kept whole (who, when and how), and the database refuses a closed epic without its closer. `crates/reeve-planning/tests/epic_closing.rs` (`erasing_a_person_replaces_closed_by_with_a_placeholder`) tests that statement.

Set `[mcp] privacy_url` to the statement's https address: the approval page links it beside the choice a person makes. Unset, the page shows no link.

### Turning it on

In this order:

1. The privacy statement says what the section above lists, and `[mcp] privacy_url` points at it.
2. `[mcp] enabled = true`, with `redirect_uris` and `client_hosts` set. Claude's values are `https://claude.ai/api/mcp/auth_callback` and `claude.ai`; ChatGPT's are `https://chatgpt.com/connector_platform_oauth_redirect` and `chatgpt.com`. For both:

        [mcp]
        enabled = true
        redirect_uris = [
          "https://claude.ai/api/mcp/auth_callback",
          "https://chatgpt.com/connector_platform_oauth_redirect",
        ]
        client_hosts = ["claude.ai", "chatgpt.com"]
        privacy_url = "https://example.com/privacy"

3. The proxy rules of this section are in place: the limits on the two documents, `/oauth/authorize` and `/oauth/token` (and, when `dynamic_registration` is on, `/oauth/register`), the real client address when a CDN sits in front, and `/mcp` unbuffered.
4. Restart the server. One person connects an app and reads a story through it; the activity log shows the approval, naming the app by its client id (with its host and name), and the connection is listed under "Connected apps" on the Tokens page. The person also adds a comment through the app (with a connection that may read and change) and checks that its entry in the activity feed names the app ("via <client>").

To turn it off again, set `enabled = false` and restart: `/mcp`, the two documents, `/oauth/authorize`, `/oauth/token`, `/oauth/register` and the approval page's API routes answer 404 (signing in to Reeve itself is unaffected). That ends no connection: each stays listed and works again if the endpoint is turned back on before it ends. To end every one, run `reeve-server --config <reeve.toml> connections-revoke-all` while the server is stopped (`docker compose run --rm --no-deps server connections-revoke-all` on the reference stack); each is logged as a `connection_revoked` entry with reason `restored`, the only reason the command writes.

## What your privacy statement must say about edited and removed comments

This applies to every instance, with or without the MCP endpoint. Revised 2026-12-28 (GRA-1054); when this part changes,
its date changes with it (kb/ADR-0019 R1).

- A comment's author can edit or remove it; nobody else can, an admin included. The author is matched by email: a
  comment imported from Jira can be changed only by the person whose email is its recorded author (most imports record
  a display name, which matches nobody). No activity entry keeps a comment's text from before an edit or a removal.
- A removal empties the comment's text at once and leaves a marker in its thread. Images pasted into the comment are
  the item's attachments: they stay on the item. Exports and database dumps taken earlier keep what they captured
  until they are rotated out (kb/ADR-0019 R5).

## CLI distribution

Every published image carries the `reeve` CLI built for its release (kb/ADR-0033): the binaries for every supported
target, `SHA256SUMS` and `VERSION` (the CLI version) in `/srv/cli`. Once `public_url` is configured, the server
serves them, two install scripts rendered with that URL, and `README.md`, a guide for people and agents on their own
computer (MCP or the CLI, install, sign in), at `/cli/` without sign-in. The web client's **Install the CLI** page
shows the same lines:

    curl -q --proto '=https' --tlsv1.2 -fsS https://<host>/cli/install.sh | sh     # Linux, macOS

    # Windows (PowerShell): TLS 1.2 first, which Windows PowerShell 5.1 may not enable by default
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12; irm https://<host>/cli/install.ps1 | iex

At start-up the server logs one line: `cli distribution: on, offering build 1a2b3c4` (the build is the first seven
characters of the CLI version), or `cli distribution: off (<reason>)` for one of four reasons:

- no `public_url` configured (the loopback default would point a remote installer at its own machine);
- no bundle: an image you built yourself carries none unless built with the bundle (below; the line points here);
- a `public_url` host that is not letters, digits, hyphens and dots, or an IP address (an underscore, say): the
  scripts print the URL unquoted in the rerun commands people paste into a shell (logged as a warning);
- a bundle that does not check out (logged as a warning, naming the defect).

While it is on, every response carries `X-Reeve-Cli: <CLI version>` (all 40 characters), and the CLI tells people
and agents to run `reeve update` when its own build differs. `REEVE_CLI_DIR` points the server at another directory
(local testing).

To check that it is on (`<host>` your `public_url`'s host):

    docker compose logs server | grep 'cli distribution'                # on, offering build <7 characters>
    curl -fsS https://<host>/cli/VERSION                                 # 40 hexadecimal characters
    curl -sI https://<host>/health | grep -i '^x-reeve-cli:'             # the same 40 characters
    for i in $(seq 50); do curl -s -o /dev/null -w '%{http_code}\n' https://<host>/cli/VERSION; done | sort | uniq -c
                                                                         # some 429s once the limit below is in place

The last check spends this address's burst, which refills at one request every two seconds: for up to about 80
seconds after it, an install or `reeve update` from the same address (anyone behind the same NAT included) can get a
429. Run it from an address nobody installs from, or wait a minute and a half afterwards.

The routes are public, so rate-limit them per client IP at the proxy. An install is four requests (the script,
`VERSION`, `SHA256SUMS`, the binary) and so is `reeve update` (`VERSION`, `SHA256SUMS`, the binary, `VERSION` again);
running it again after a failure repeats them. For nginx, 30 a minute per IP with a burst of 40 served at once,
answering 429 over the limit (nginx's default is 503,
[`limit_req_status`](https://nginx.org/en/docs/http/ngx_http_limit_req_module.html#limit_req_status)):

    # in the http block
    limit_req_zone $binary_remote_addr zone=reeve_cli:10m rate=30r/m;

    # in the server block, before the general proxy location
    location ^~ /cli/ {
        limit_req zone=reeve_cli burst=40 nodelay;
        limit_req_status 429;
        proxy_pass http://127.0.0.1:7474;
    }

Size the burst at about four times the people and agents that install or update at once from one address (an office
behind one NAT, a CI runner pool): 40 lets ten through together. The burst admits one larger spike per address; it
does not raise what an address can download over time, which the rate (one request every two seconds) still caps. Set
it too low and the cost is real: a `reeve update` that gets a 429 fails, and an agent that was told to update stops
trying for the rest of its session (kb/ADR-0033 R8), running the old build until someone updates it. `nodelay` serves
the burst at once rather than spacing it out, so no client waits on the proxy; nginx 1.15.7 and later can instead
serve the first few at once and delay the rest (`burst=40 delay=10`), which is kinder to bandwidth but makes a large
office's updates slow rather than refused.

Behind a CDN, `$binary_remote_addr` is the CDN's address unless your real-IP settings restore the client's; keep them.
A per-IP limit caps neither total bandwidth nor what people behind one shared address can download together.

An image you build yourself serves no CLI unless you give the build the bundle, and the reference stack builds its
own image (`docker compose up -d --build`). The bundle is published as `ghcr.io/mindful-stack/reeve-cli:<CLI
version>`, where the CLI version is what `scripts/cli-version.sh` prints for your commit (a full clone is needed).
`docker-compose.yml` alone builds without it, as it always has; `docker-compose.cli.yml` adds it to the build as the
`cli` context, named by `REEVE_CLI_BUNDLE` (`build.additional_contexts`, which needs Compose 2.17 or later according
to its documentation; checked here with Compose 5.6.1). Build this way:

    v=$(scripts/cli-version.sh) && REEVE_CLI_BUNDLE=$v docker compose -f docker-compose.yml -f docker-compose.cli.yml up -d --build

The `&&` stops when the CLI version cannot be computed (a shallow clone, say), and compose refuses to start when
`REEVE_CLI_BUNDLE` is unset or empty, so neither builds an image without its bundle by accident. Use this command for
**every** build, upgrades included: a plain `docker compose up -d --build` builds an image without a bundle, which
turns distribution off (the log says `cli distribution: off (no bundle …)` at `info`, and responses lose
`X-Reeve-Cli`, so no CLI is told to update). Do not pin `REEVE_CLI_BUNDLE` in `.env` either: the value changes
whenever the CLI does, and a stale one builds the previous CLI version's bundle into the image, which the server then
offers. Keep the variable to this one command rather than exporting it. Naming files with `-f` stops compose from
reading `docker-compose.override.yml` by itself: if you have one (the decision check's keys, below), add
`-f docker-compose.override.yml` after the other two.

or, with plain Docker:

    docker build --build-context "cli=docker-image://ghcr.io/mindful-stack/reeve-cli:$(scripts/cli-version.sh)" .

The alternative is to run the published image (`image: ghcr.io/mindful-stack/reeve:<sha>` in place of `build:`),
which carries its bundle already. A commit whose CLI version was never published (a fork's own CLI change) has no
bundle; build without it.

That pull works without signing in only while the `reeve-cli` package is public. The first release that publishes
it creates the package with the organization's default visibility, which may be private: a maintainer then sets it
to public once, in the package's settings (Danger Zone, Change visibility). If the release workflow's token may not
create the package at all, `.github/workflows/cli.yml`'s header gives the one-off manual way to create it and grant
this repository write access.

An instance older than this feature has no `/cli/` routes: `curl … | sh` against it fails, and `reeve update` says
the server does not distribute the CLI. Upgrade the instance first.

**Turning it on for an existing instance**, in order:

1. Configure `public_url` (already set with `[oidc]`; a token-only instance may have none, and stays off).
2. Add the `reeve_cli` zone and the `location ^~ /cli/` block above to the proxy, check it (`nginx -t`) and reload it
   (`systemctl reload nginx`, or `nginx -s reload`). Without them `/cli/` still works, through the general location,
   with no rate limit: working is not the same as done.
3. On the reference stack, which builds its own image, build with the bundle (the `docker-compose.cli.yml` command
   above, on every build from now on), or run the published image.
4. Restart, and run the checks above: the log line says `on`, `/cli/VERSION` and `X-Reeve-Cli` name the same CLI
   version.
5. Tell everyone to run the install line once (the **Install the CLI** page in the account menu shows it). A `reeve`
   built with `cargo install` (or `cargo build`) is unstamped: it never shows the update notice, so it never learns
   that the server offers a different build. The first install is the one step that cannot happen by itself; after it,
   `reeve update` keeps each CLI on the build the server offers.

## GitHub webhook

Pull requests whose branch names a story (`ABC-12-fix-login`, `feature/abc-12`; the key starts the branch's last path segment, any case) show on that story with their status: draft, open, merged or closed. The status is informational only: a merged pull request never moves a story. Branches named after a Jira key from before the import (`SCRUM-11-old`) resolve to the story imported from that key when `SCRUM` is listed in `legacy_prefixes`: list the Jira delivery project key (stories, bugs, tasks), not the discovery project, whose ideas import as initiatives.

1. Add a `[github]` section to the configuration and restart the server:

        [github]
        webhook_secret = "<a random string of at least 16 characters, e.g. openssl rand -hex 32>"
        repos = ["Acme/portal"]   # owner/name of every repository whose events are accepted
        legacy_prefixes = ["SCRUM"]   # optional: the Jira delivery project key; its branch names resolve through external_ref

   Without the section `/webhooks/github` answers 404.
2. In each repository listed in `repos`: **Settings → Webhooks → Add webhook**. Payload URL `https://<host>/webhooks/github`, content type `application/json`, the same secret, and "Let me select individual events" with only **Pull requests** ticked. GitHub sends a `ping` on creation; a green tick on it means the signature checked out.
3. The reverse proxy forwards `/webhooks/*` to the server (see above).

Every delivery must carry a valid `X-Hub-Signature-256` for the secret; anything else gets 401. Events from repositories not in `repos`, branches that name no story, pull requests from forks (a head repository other than the repository itself, or none: a deleted fork), events other than pull requests, and events that change nothing visible (a push, a label) get 202 and change nothing. Bodies over 2 MB are refused with 413 before the handler runs; that is far above pull-request payload sizes (tens of KB). The activity log records each link and status change as actor `github` via `system`.

### Failed deliveries

GitHub does not retry a delivery that got a non-2xx answer. The webhook answers 500 only when the database failed (logged with the `X-GitHub-Delivery` id), so after a database outage open the repository's **Settings → Webhooks →** the Reeve hook **→ Recent Deliveries**, pick each delivery with a non-2xx response and press **Redeliver**. With the GitHub CLI:

    gh api repos/<owner>/<repo>/hooks                                   # find the hook id
    gh api repos/<owner>/<repo>/hooks/<hook_id>/deliveries              # list deliveries with their status codes
    gh api -X POST repos/<owner>/<repo>/hooks/<hook_id>/deliveries/<delivery_id>/attempts   # redeliver one

A redelivery is safe: an event older than what is stored is ignored, and a repeat of the stored state changes nothing. One edge: redelivering the earlier of two events that carry the same `updated_at` flips the status back and logs `pr_updated` again; the next event on that pull request corrects it.

## Board settings

The board asks for stories with `GET /api/v1/stories?done=recent`, which leaves out stories done longer ago than a window; the other columns are unaffected, and the done column's heading says how far back it reaches ("done · last 14 days"). The window is configured in `reeve.toml`:

    [board]
    done_window_days = 14

- `done_window_days` (default `14`, allowed `1` to `3650`; a value outside the range stops the server at start) is how many days back a done story still counts as recent. The cutoff is computed from the request time. Stories imported already done have no completion time and are never recent. `?done=all` (the default for API callers) returns every story.

`[events] poll_ms` (default 2000, 10–10000): how often the live event stream reads the activity log. Lower means
fresher boards and TUIs at the cost of one small query per open stream per interval.

## Cut-over day: importing Jira

`reeve import jira` reads the Jira Product Discovery project (ideas → initiatives) and the software project (epics, stories, bugs, tasks and their comments) through the Jira Cloud API and creates them in Reeve. Without `--apply` it is a rehearsal: it reads everything, prints the report and writes nothing. The importer only creates: every item keeps its Jira key as its external reference (`SCRUM-11`, comments as `jira-comment:<id>`), so a second `--apply` against the same database creates nothing and reports everything as existing. Stories in progress, in review or testing are created in that state with the label `legacy-import`, and the epic and initiative above each get a discovery mark by the importing admin; none of this is an override, so the override count does not see it.

What is not imported: Confluence, sprints, attachments beyond a link, and comments on ideas and epics (those are never read). Comments are read and imported for stories, bugs and tasks; the comments of an issue that is skipped are listed as skipped.

### The mapping file

Copy `jira-import.example.toml` to `jira-import.toml` and adjust it to the site; `--mapping jira-import.toml` names it on every run.

- `site` is the Jira site (`--site <url>` overrides it); `api_base` is needed only for scoped API tokens (`https://api.atlassian.com/ex/jira/<cloudId>`). Both must be https; plain http is accepted only for a loopback host (a local fake or proxy). `email` plus the API token in `JIRA_TOKEN` (or the variable named by `--token-from-env`) is the basic auth.
- `discovery_project` and `delivery_project` are the two project keys: each an uppercase letter followed by uppercase letters or digits, and the two must differ. `bucket_field` and `target_date_field` are the site's custom field ids for the idea bucket and target date.
- `idea_link_type` is the link type joining ideas to delivery epics. It has no default, and `--apply` refuses an empty one; a rehearsal lists every link type it saw, so take the name from there.
- `[bucket_to_horizon]` values must be horizon buckets of the instance (`horizon_buckets` in `reeve.toml`); `[status_to_delivery]` maps to `todo`, `in_progress`, `in_review`, `testing`, `done`; `[resolution_map]` and `default_resolution` to `completed` or `dropped`; `[type_to_kind]` to `story`, `bug` or `chore`. An idea with an unmapped bucket, an issue with an unmapped status or type, is skipped and reported.
- `[owner_map]` maps a Jira accountId to an email for assignees whose email Jira hides. An assignee resolved neither way is reported and the owner is left empty. Owners are stored as text; the import never creates users.
- `acceptance_heading` (default `Acceptance criteria`) is the description heading whose section becomes a story's criteria.
- Epics are the issues whose type is named exactly `Epic`. A site that renamed or localised its Epic type sees every epic skipped as an unmapped type: rename the type back in Jira for the import, or extend the importer.

The import needs an admin (`admins` in `reeve.toml`) with an interactive token; `--apply` additionally needs `[import] enabled = true` on the server (without it the import endpoints answer 404, and the CLI stops before reading Jira with "import is switched off on this instance"). Every run, a rehearsal included, checks the mapping against the instance (allowed values, `horizon_buckets`, project keys, URLs) before reading Jira and stops on the first error. Exit status: 0 success; 2 the server refused the caller (not an admin with an interactive token, or a create answered `forbidden` or `unauthenticated`); 1 any other failure (a mapping error, a missing Jira token, the switch off, a Jira page that failed, a create that failed validation or got no answer). With the global `--json` flag every report prints as `{"outcome":"ok","value":<report>}`, partial failures included (they are in `value.apply.failed`, and the exit status says so); a run that ends without a report prints the error envelope with code `forbidden`, `validation` (mapping, token, switch off) or `internal` (a Jira page that failed, with `page`, `status` and `written: false`).

### The day

1. **Rehearse against the real site, days ahead.** On an instance configured like the target (the same `horizon_buckets`), as an admin with an interactive token:

        JIRA_TOKEN=<api token> reeve import jira --mapping jira-import.toml

   Show the report to the team. It lists the planned initiatives, epics, stories and comments (by kind and by delivery state), the link types seen, the stories that would be grandfathered and their epics and initiatives, and the warnings in groups: skipped ideas, orphan epics (no idea link), orphan epics (idea skipped), skipped issues, skipped comments, stories whose parent is not in the plan, the default resolution applied, owners left empty and titles truncated to 200 characters. Fix the mapping until the report is right: buckets and statuses until nothing is skipped by mistake, `idea_link_type` from the link types the report lists, and an `owner_map` entry for every unresolved owner. Check the two orphan groups by hand: an epic with no idea link imports without an initiative, and so does an epic whose idea was skipped. A rehearsal that fails to read a page ends with "nothing written: a partial fetch is never imported"; nothing is ever imported from a partial fetch.
2. **Announce the cut-over and set Jira read-only.**
3. **Import into a fresh database.** Stop the server and start from an empty database: with the reference compose file, `docker compose down -v` (it removes the stack's `reeve-pg` volume, so the rehearsal's data goes with it). Set `[import] enabled = true` in `reeve.toml` (the admin must be listed in `admins`), start the stack (`docker compose up -d`) and run `docker compose exec server reeve-server migrate` (`serve` migrates on start as well; the explicit run reports a failure directly). Issue the admin's interactive token (`docker compose exec server reeve-server token-issue --email <admin> --kind interactive`, then `echo "<token>" | reeve auth set-token --url https://<host> --token-stdin`). Without compose, do the same by hand: stop the server, drop and recreate its PostgreSQL database (or point `database_url` at a new, empty one), edit the server's `reeve.toml`, start the server, and run `reeve-server migrate` and `reeve-server token-issue` on the host with the same config (`--config` or `REEVE_CONFIG`). Run the import and keep its report (`pipefail` keeps the import's exit status through `tee`):

        set -o pipefail
        JIRA_TOKEN=<api token> reeve import jira --mapping jira-import.toml --apply | tee import-report-<date>.txt

   The apply creates initiatives, then epics, then stories, then comments. A create that fails is listed at the end with its Jira key, step, code and message, and everything below it is reported "skipped: parent <key> failed" and never sent; the rest continues. A failure that refused the caller (`forbidden`, `unauthenticated`) or got no answer stops the run: nothing more is sent, and every remaining item is reported "skipped: run stopped after <key> failed (<code>: <message>)". After fixing the cause, running `--apply` again is safe: what exists is reported as existing and only the missing items are created.
4. **Take the first export:** `reeve export --out backup-<date>.json`. It is the whole instance as one JSON document, written with mode 0600 (it holds every user's email): the readable record. The restore source is a database dump (see "Backup and restore"); take the first backup now and rehearse the restore before the team starts writing.
5. **Switch the import off:** set `[import] enabled = false` (or remove the section) and restart the server (`docker compose restart server`), so nobody can later create in-progress stories or back-dated comments through the import endpoints.
6. **Configure the GitHub webhook** (see "GitHub webhook" above) and verify it with a test pull request whose branch names a story: it shows on the story, and the activity log records `pr_linked` by `github`. Deliveries that failed are not retried by GitHub; redeliver them by hand (see "Failed deliveries").
7. **Confirm the scheduled decision check** (see "Scheduled decision check"): `systemctl list-timers reeve-decision-check.timer` shows the next run, `systemctl --failed` does not list it, and on the decisions page (reloaded) a decision with a record says "checked" within the last 15 minutes.
8. **Rollback, same day only.** Until anyone has written to Reeve, rolling back is re-enabling Jira writes and telling the team. From the next day, fix forward in Reeve.

Things to know:

- A re-run after a change to the mapping or to `reeve.toml` (a horizon bucket renamed or removed in `reeve.toml`, a different key prefix) may answer a validation error for an item that already exists, instead of reporting it as existing: every item is validated before it is looked up. The fix is to run with the mapping and configuration of the first apply.
- An external reference must look like a Jira key (`SCRUM-11`) and must not start with the instance's own prefix (`ABC-`): import into an instance whose `key_prefix` differs from both Jira project keys. A comment needs a non-blank body and author (the importer writes `_(empty comment)_` for an empty Jira comment, and an author Jira does not name as `Unknown (Jira)`), and an item needs a non-blank title: an issue with an empty summary fails its create with a validation error, and its comments are skipped.
- The export's `exported_at` is the time the request was authenticated, taken before the snapshot's first statement, so a change committed in between is in the document even though it is later than `exported_at`.

## Scheduled decision check

The planner never reads a record itself (kb/ADR-0004 R1): `reeve decision check` reads each linked record on its repository's default branch from a *household* of clones and posts what it found. In the reference stack it runs every ten minutes inside the server container, started by a host timer; the household lives in the `reeve-household` volume, which the server process never reads, and needs no backup (the next run clones whatever is missing).

Only an admin's check stores *accepted*, the result that satisfies a decision. A member's `reeve decision link` still runs its immediate check; when that finds the record accepted it says `held: accepted on the default branch; stored by the next scheduled check run by an admin`, exits 0, and the decision stays "unchecked" until the scheduled run. Every other result is stored from any caller.

A run logs a decision's result in the activity log (`checked`) only when it changed; a run that finds what the last one found moves only the decision's "checked" time, so the activity page keeps people's entries rather than one per decision per run. A decision someone links, relinks, edits (title, decider or due date) or closes while a run is under way is *skipped* by that run (the journal says `skipped: it changed … during the run, so the next run checks it`), not a failure: the next run checks its new state. Such a run sends the page no live update, so an open decisions list (on the decisions page, an epic, an initiative or a story) reloads itself every two minutes while the tab is visible, and the "checked" time stays current without a reload.

### Upgrading: repository names

From this release a `[[repos]]` name must be a single directory name: not empty, not starting with `.` or `-`, and without `/`, `\`, whitespace, control or direction characters. The rule is checked when the configuration loads, so an instance whose `reeve.toml` has, say, `name = ".github"` stops starting (`serve` and every other subcommand exit 1 with `[[repos]] name ".github" is refused: a record's repository must be one plain directory name …`). Before upgrading, check the names (`grep -A1 '^\[\[repos\]\]' reeve.toml`). To rename one:

1. Note the decisions that link the old name: the `record.repo` of each in `reeve --json decision ls`.
2. Change `name` in `reeve.toml` (for example `.github` to `github-org`; the name is the planner's own label, the `url` still names the repository) and start the new version.
3. Relink each of those decisions under the new name: `reeve decision link <id> --repo <new name> --path <same path> --record <same record id> --household <household>` (add `--pr` if it had one). Until the relink the stored reference names a repository that is no longer configured, so the check reports it unreadable and the scheduled run fails. A relink resets the decision's check result to unchecked, which blocks the stories it guards, and checks it at once from `--household`: a directory that holds a clone of the repository at `<household>/<new name>`. The scheduled run's household is `/var/lib/reeve/household` in the server container, and its clone is still under the old name, so on a machine without such a clone (and inside the container, until the next run clones the new name) the immediate check reports the record unreadable and the command exits 1. The link is stored all the same, and the next scheduled run (within ten minutes) clones the repository under its new name and stores the result.

### Upgrading: one-line titles and the `plan:` key prefix

Migration 1019 cleans stored item titles, criteria, web link titles and template names once (tabs and line breaks become a space, direction characters are deleted), and every write refuses them from then on. A title or template name left empty becomes `untitled`, and an emptied criterion is removed. Two template names at one level that clean to the same name are both kept, the later one given the next free number (`Spec (2)`, shortened to fit 100 characters). Each changed item and template moves on one version. The migration rewrites text in place and cannot be undone: take a backup first (see "Backup and restore"). A single create of an initiative, an epic, a story or a required decision refuses an idempotency key starting with `plan:`, which belongs to `reeve apply`; comments are not affected. Before upgrading, check that no such key was written by hand: `SELECT idempotency_key FROM stories WHERE idempotency_key LIKE 'plan:%'` (and the same for `epics`, `initiatives` and `required_decisions`) should list only keys your plans made.

### Set it up

1. **Repositories.** Give every `[[repos]]` entry in `reeve.toml` the `url` to clone from, without credentials in it. `docker compose exec server reeve-server repos` prints what the check will clone (`name<TAB>url`) and warns about an entry without a url. Public repositories need nothing more; private ones need a deploy key (next section).
2. **A token for the check.** The check posts as an admin with an automation token. Give it a dedicated identity rather than a person's, so disabling a person does not stop the check: add an address such as `reeve-check@your-domain` to `allowed_emails` and `admins` (it never signs in, so it needs no Google account), run `docker compose restart server`, then issue its token straight into a root-only file, so it is never shown:

        sudo install -d -m 0700 /etc/reeve
        cd /opt/reeve && sudo sh -c 'umask 077; docker compose exec -T server reeve-server token-issue --email reeve-check@your-domain --kind automation --label decision-check > /etc/reeve/decision-check.token'

   `/opt/reeve` stands for the directory holding `docker-compose.yml` throughout this section. The token can do what an admin can, including disabling users: keep the file root-only, and if it leaks run `docker compose exec server reeve-server user-disable --email reeve-check@your-domain` (it revokes the token; issue a new one after re-enabling the identity from the web client's users page).
3. **Check that compose passes standard input and the exit status** (the timer relies on both):

        cd /opt/reeve && sudo docker compose exec -T server reeve-decision-check </dev/null; echo "exit $?"

   It must print `reeve-decision-check: no token: set REEVE_TOKEN or pass an admin's automation token on standard input` and `exit 2`. `exit 0` means this compose does not pass the exit status through, and the timer could not report a failed run.
4. **Install the timer.** The service runs `docker compose exec -T server reeve-decision-check` in `WorkingDirectory=/opt/reeve` with the token file as its standard input; change `WorkingDirectory=` if the stack lives elsewhere (it must be the directory `docker compose up` runs from, so compose finds the same project).

        sudo cp deploy/systemd/reeve-decision-check.service deploy/systemd/reeve-decision-check.timer /etc/systemd/system/
        sudo systemctl daemon-reload
        sudo systemctl start reeve-decision-check.service
        systemctl status reeve-decision-check.service
        sudo systemctl enable --now reeve-decision-check.timer
        systemctl list-timers reeve-decision-check.timer

   The first run clones every repository (`reeve-decision-check: cloning <name>` in the journal) and ends with the check's summary (`checked N decision(s), 0 held, 0 skipped, 0 unreadable, 0 failed`); `status` then shows `status=0/SUCCESS`.
5. **Look at the decisions page** (reload it): every decision with a record says "checked" within the last 15 minutes. The timer fires every ten minutes, each start up to two minutes late (`RandomizedDelaySec=60` and systemd's one-minute accuracy), the run itself takes a while, the open page reloads the list every two minutes and its label moves once a minute, so a healthy decision can read "checked 14m ago"; one older than 15 minutes means runs are failing or not starting. The timer has no `Persistent=`: after the host boots, the first run is the next ten-minute tick (a catch-up run at boot would start before compose has the server up and fail on every boot). That tick can still fall right after boot, before the server is up: that first run may fail once (a red unit in `systemctl status`), and the next tick recovers.

Without systemd, a cron entry (`/etc/cron.d/reeve-decision-check`) does the same; `flock` keeps runs from overlapping, and a failure is visible only in the log:

    */10 * * * * root cd /opt/reeve && flock -n /run/lock/reeve-decision-check docker compose exec -T server reeve-decision-check < /etc/reeve/decision-check.token >> /var/log/reeve-decision-check.log 2>&1

### Private repositories

A GitHub deploy key opens one repository, so each private repository gets its own read-only key and an ssh host alias that selects it. On the host:

    sudo install -d -m 0700 /etc/reeve/ssh
    sudo ssh-keygen -t ed25519 -N '' -C reeve-check-knowledge-base -f /etc/reeve/ssh/knowledge-base
    ssh-keyscan github.com | sudo tee /etc/reeve/ssh/known_hosts

Add `/etc/reeve/ssh/knowledge-base.pub` to the repository as a deploy key without write access, and compare the `known_hosts` lines with GitHub's published SSH key fingerprints. Then write `/etc/reeve/ssh/config` (paths are as the container sees them):

    Host github-knowledge-base
      HostName github.com
      User git
      IdentityFile /var/lib/reeve/ssh/knowledge-base
      IdentitiesOnly yes
    Host *
      BatchMode yes
      StrictHostKeyChecking yes
      UserKnownHostsFile /var/lib/reeve/ssh/known_hosts

and use the alias in the url: `url = "git@github-knowledge-base:Acme/knowledge-base.git"`. The web client's link to a record is built from this url too (`https://<host>/<org>/<repo>/blob/HEAD/<path>`, GitHub's layout; it works for `https://`, scp-style `git@host:org/repo` and `ssh://git@host/org/repo` urls), so the link carries the url's host: an ssh host alias like `github-knowledge-base` is not a web host, and the link then does not resolve. A host without a dot (an alias) gets no link at all, so a record in such a repository shows without one. Operators who use aliases should set the repository's web address in `reeve.toml` next to its `url`:

    [[repos]]
    name = "knowledge-base"
    url = "git@github-knowledge-base:Acme/knowledge-base.git"
    browse_url = "https://github.com/Acme/knowledge-base"
    adr_dir = "docs/adr"

`browse_url` must be an `https://` URL whose host has a dot (anything else stops the server starting); it takes precedence over the address derived from `url`, and records link to `<browse_url>/blob/HEAD/<path>`. Mount the directory and name the config in `docker-compose.override.yml` next to `docker-compose.yml` (compose merges it on `up`), then `docker compose up -d`:

    services:
      server:
        environment:
          GIT_SSH_COMMAND: ssh -F /var/lib/reeve/ssh/config
        volumes:
          - /etc/reeve/ssh:/var/lib/reeve/ssh:ro

The keys must stay root-only (`ssh-keygen` writes them 0600; ssh ignores a key others can read). Do not add `ControlMaster`/`ControlPersist` for these hosts: a persisting master outlives the git that started it, keeps the run's lock open and leaves the deadline's process group, so the next run finds the lock held and fails (exit 2). The script never changes an existing clone: to change a repository's url later, run `docker compose exec server git -C /var/lib/reeve/household/<name> remote set-url origin <url>`.

### When a run fails

The run's exit status is the unit's: `systemctl --failed` lists `reeve-decision-check.service`, and `journalctl -u reeve-decision-check.service` says why. 1: a record could not be read (a missing clone, a failed fetch, an unset `origin/HEAD`), a result was not stored, or a result was held because the token is no longer an admin's (the scheduled run uses `reeve decision check --strict`); each such decision keeps its last result. 2: the server refused the token, the token is not an admin's, another run still holds the lock, or the script refused to start (no token, a repository name that is not one directory name, a clone that failed). 124 (137 if it had to be killed): the run took longer than `REEVE_CHECK_TIMEOUT` (default 480 seconds; set it in the server's compose `environment:`, below the unit's `TimeoutStartSec=9min`) and was stopped with every process it started. Any other status comes from `reeve-server repos` (a configuration that does not parse) or from compose itself (the server container is not running).

Runs never overlap: each holds a lock on `.decision-check.lock` in the household volume until its last process is gone. Anything a run starts that detaches and outlives it holds the lock too, past the deadline. The script therefore runs git's own housekeeping (the `gc --auto` or `maintenance run --auto` a fetch starts) in the foreground (`gc.autoDetach=false`, `maintenance.autoDetach=false`, through `GIT_CONFIG_COUNT`, which the git that `reeve` runs inherits; added after any `GIT_CONFIG_*` settings the container already has, which are kept), so it stays inside the lock and the deadline; housekeeping is not switched off, so the household does not grow without bound. An ssh connection master (`ControlPersist`) would do the same, hence the advice above. A clone is made in `.clone-<name>` and renamed into place only when complete, so an interrupted run never leaves a half clone; the next run removes the leftover and clones again.

"Not found" is stored only when `origin/HEAD` resolved and the file is absent from that commit's tree; with origin unreachable the record is reported unreadable instead. A file that exists there but whose front matter cannot be parsed is stored as not accepted (status "unparsable front matter"), because that is a fact about the record. `decision link` accepts only repository names listed under `[[repos]]`; an empty list rejects every link, so configure the repositories before linking records.

### By hand, outside the container

Any machine with `reeve`, git and a household can run the same check, with an admin's automation token:

    REEVE_URL=https://planner.example.com REEVE_TOKEN=<automation token> reeve decision check --household /path/to/household

The household directory must hold a real `git clone` of each repository named in `reeve.toml` `[[repos]]`, at `<household>/<repo-name>`, with `origin/HEAD` set (`git remote set-head origin -a`), and git credentials that work without a prompt. A host that is not set up this way cannot fetch or read the record; the checker then stores nothing for those decisions (each keeps its last result), reports them as `unreadable` and exits 1, so the misconfiguration is noticed without flipping accepted decisions back to blocked.

## Backup and restore

The restore source is a `pg_dump` archive of the planner's database. It holds everything: users, token hashes (people stay signed in and automation keeps working after a restore), idempotency keys (a create retried after the restore still deduplicates), the key sequence, the activity log with its ids, and the migration table. Store a dump like a secret: it holds every user's email and every token hash. The JSON export is the readable record taken beside it, and what a restore is checked against; nothing restores from the export.

Attachments (images on items) are in the dump too, as 1 MiB chunks in the database (kb/ADR-0022), so the dump grows with
them and the export lists only their metadata. A deleted image is gone from the database at once, but stays in every
dump taken before the delete until that dump is rotated out: a request to erase an image is complete only once those
backups are gone. An image uploaded and never saved with any text is kept for at least seven days, and deleted by the
next upload after that.

### Releases and rollback

Migration 1017 lets an epic be closed (GRA-570): `epics` gains `closed_at`, `closed_by`, `resolution` and `merged_into`.
A web tab opened before the deploy needs a reload. A rollback past this release restores the pre-release backup (see
"Restore after an incident"): every closing since that backup is lost, and the stories a merge moved go back to the
epic they were in at the backup.

Release 0.10.0 replaces the urgent mark's `expires_at` and `active` with `stale_since`, `stale` and `age_days`
(kb/ADR-0024): a mark no longer expires, it turns stale. Every answer that holds a marked item changes, so a `reeve`
CLI older than 0.10.0 fails to read `story ls|show|context`, `epic show`, `initiative show`, the board, the TUI and
`war-room ls` (and the Lorekeeper skills that run them) once any item carries a mark, until `reeve update` (the CLI
says so, kb/ADR-0033 R6); a web tab opened before the deploy shows the new fields after its next page load. No
migration: the stored columns are unchanged, so a rollback needs no restore; it breaks the other way round, though:
after a rollback past 0.10.0, a CLI already at 0.10.0 fails on the same commands until `reeve update` installs the
older build the server offers, and an open web tab needs a reload. Restoring is unchanged (restore with the
image that made the backup, then upgrade); only a restore rehearsal that exports a backup taken before this deploy
with the 0.10.0 image sees the mark fields differ, so rehearse against the new image with a backup taken after the
deploy.

Migration 1018 adds `edited_at`, `removed_at` and `version` to `comments` (GRA-1054), so a comment's author can edit or remove it
(`reeve comment edit`, `reeve comment rm`, and the card drawer). As for 1013, a rollback past this release restores the
pre-release backup (see "Restore after an incident"), and every edit and removal since that backup is lost: a removed
comment's text comes back with the restore.

Migration 1016 gives every comment a thread (`thread_id`, backfilled from the comment's id), plus `split_from` and
`local_agent_session`. It also adds the `asks`, `ask_recipients` and `comment_mentions` tables. As for 1013, a rollback
past this release restores the pre-release backup (see "Restore after an incident"), and every comment, reply and split
written since that backup is lost. From this release a comment longer than 8 000 characters is refused (400), through
the API and through the MCP `add_comment` alike.
With the next release (GRA-1372) comments can also mention and ask people, and asks are answered and withdrawn; a
rollback loses those as well. A `reeve` CLI at that release talking to a rolled-back server sends `--mention`, `--ask`,
`--reply` and `--answers`, which the old server does not know and drops. The CLI notices (the comment it gets back has no
thread, mention or ask), reports an error naming the flags and the id of the plain comment the old server stored, and
exits 1.

Migration 1015 adds the `brief_templates` table. As for 1013, a rollback past this release restores the pre-release
backup (see "Restore after an incident"), and every brief template created or changed since that backup is lost; a
brief that was started from one is an item's text and is kept or lost with its item. From this release the `reeve`
CLI asks for the level's default template when `reeve initiative create` or `reeve epic create` is given no brief
(`--no-template` starts empty); an older CLI, a script that calls the API and a web tab opened before the deploy ask
for none and start empty, as before.

Migration 1014 adds the `web_links` table (kb/ADR-0031). As for 1013, a rollback past this release restores the
pre-release backup (see "Restore after an incident"), and every web link added since that backup is lost.

Migration 1013 adds the `item_links` table (kb/ADR-0031). The server refuses to start on a database that has a
migration it does not know (the same strict `VersionMissing`), so a rollback past this release restores the
pre-release backup (see "Restore after an incident"), and every item link added since that backup is lost.

Migration 1012 adds the promise columns to the epic and story tables (kb/ADR-0025). The same strict `VersionMissing`
applies: the 0.4.0 image refuses to start on a database that 1012 has been applied to, so a rollback past this release
restores the pre-release backup (see "Restore after an incident"), and every promise set since that backup is lost.
Two clients built before this release meet the new decision-queue reason (`promise`): a `reeve` CLI older than 0.5.0
fails `reeve decision ls --queue` as soon as any decision is needed for a promise (update the CLI), and a web tab opened
before the deploy words a promise reason as "… is in discovery" until it is reloaded.

Migration 1011 adds the `attachments` and `attachment_chunks` tables. The server refuses to start on a database that
has a migration it does not know (sqlx's `VersionMissing`, kept strict on purpose), and `reeve-server export` refuses
it too, so the image from before this release cannot run against a database that 1011 has been applied to. A rollback
past this release therefore restores the pre-release backup (see "Restore after an incident"), and every image
uploaded since that backup is lost; the Markdown that showed them keeps links that answer 404 after the next upgrade.

Migration 2005 adds MCP connections and refresh tokens and gives every MCP token a connection. A rollback past the release that carries it therefore restores the pre-release backup (see "Restore after an incident"), and every connection made since that backup is lost: people connect again.

Migration 2006 adds the table of apps that registered themselves, and to each connection the app's host as people were shown it. A rollback past the release that carries it restores the pre-release backup (see "Restore after an incident"); apps that registered since that backup register again (the person removes the connector in the app and adds it again).

Migration 1009 adds the urgent-mark columns to the initiative, epic and story tables. A rollback past the release that carries it therefore restores the pre-release backup (see "Restore after an incident"), and urgent marks made since that backup are lost. The image from before this release has no `reeve-server export --at` (its export computes no urgency, so there is nothing to pin to an instant): with that image, the step 5 check runs `export` without `--at`, as its snippet does when `export --help` does not list it, and `scripts/restore-rehearsal.sh` probes the same way.

### Back up

On the host, in the directory holding `docker-compose.yml`. This is the command the host's backup script runs:

    scripts/backup.sh /var/backups/reeve

It writes `reeve-<stamp>.dump` (`pg_dump -U reeve -d reeve --format=custom --no-owner` in the postgres container) and `reeve-<stamp>.json` (`reeve-server export` in the server container) into the directory and prints their paths. Both are written to fresh temporary files created with mode 0600 and get their final names only when both commands succeeded and the archive read back whole (`pg_restore -f /dev/null` reads every entry; the script also checks the `PGDMP` header, which says only that the file starts like an archive); nothing at a final name is ever overwritten. Exit status 0: both published. 2: nothing was published (a step failed, the export came back empty, the stamp was not letters and digits, or a file of that name appeared meanwhile); the message says which. Treat anything but 0 as "no backup was taken". The published pair is hard-linked from the temporaries, so the backup directory must be on a filesystem that supports hard links (a local ext4 or xfs disk does; some network and FUSE mounts do not, and the script then exits 2). A `kill -9` (or a power cut) of the script skips its cleanup and can leave hidden `.reeve-<stamp>.dump.*` and `.reeve-<stamp>.json.*` temporaries (mode 0600, never a final name) in the directory: delete them by hand, and prune them out of any sync that copies hidden files. Every `docker compose exec` in this section has `-T`: there is no terminal, and a terminal would corrupt the binary archive.

`pg_dump` reads one consistent snapshot and does not block the running server's reads or writes; do not run `reeve-server migrate` or upgrade the server while a dump runs (the schema change waits for the dump, or the dump fails). `reeve-server export` reads the database directly, needs no token, never writes, and refuses a database whose migrations differ from the binary's.

Without compose, with a PostgreSQL 16 client and the password in `~/.pgpass` rather than in the URL (keep it out of the process list), the same steps by hand:

    set -e    # stop at the first failing command: no export after a failed dump
    umask 077
    stamp=$(date -u +%Y%m%dT%H%M%SZ)
    tmp=$(mktemp ".reeve-$stamp.dump.XXXXXX")
    trap 'rm -f "$tmp"' EXIT
    pg_dump --format=custom --no-owner -d "<database_url>" > "$tmp"
    pg_restore -f /dev/null < "$tmp"
    ln -T "$tmp" "reeve-$stamp.dump"
    reeve-server --config <reeve.toml> export --out "reeve-$stamp.json"

`ln -T` refuses any existing name and runs only when `pg_dump` succeeded and the archive read back whole; `--out` writes a fresh 0600 file and renames it into place, replacing a file of that name that exists already.

### Restore after an incident

Anything written after the dump is lost; the restored activity log's last entry says how far it reaches. Use a dump `scripts/backup.sh` published (exit status 0), and restore with the server image that took it: upgrade afterwards, as a separate step, so the check in step 5 compares like with like. The server stays stopped until step 8, so no request or webhook changes the restored data before it is checked. Pause the scheduled backup for the duration of the restore, so it does not take a dump of a half-restored database, and stop the scheduled decision check (step 2 to step 9), which writes to the planner every ten minutes: while the server is stopped each run fails, and once it starts again a run would write to the restored instance before it is confirmed. The dump holds the database only: `reeve.toml` (the OIDC secrets, the webhook secret, the database password) is not in it, so keep a copy of it separately as a secret; the configured admins decide the roles in the export, so a different `reeve.toml` makes the step 5 comparison differ. The same file is the access floor (see "Access"): a grant in the dump that the restored floor no longer allows is kept, marked `not allowed` and inert, until an admin revokes it. To get the image that took the dump, check out the commit that was deployed at the time and run `docker compose build`.

1. Read the whole archive before anything is dropped: `docker compose exec -T postgres pg_restore -f /dev/null < reeve-<stamp>.dump` (a shell redirect or a pipe, the same) must exit 0. It reads every entry, table data included, into no database, and fails on a truncated or foreign file. (`pg_restore --list` is not enough: it reads only the header and the table of contents, and an archive cut in its table data passes it.)
2. `sudo systemctl stop reeve-decision-check.timer` (and wait for a run in progress: wait while `systemctl is-active reeve-decision-check.service` says `activating`; once the run is over it says `inactive`, or `failed` if the last run failed, as it is likely to while the server is broken), then `docker compose stop server`.
3. Keep the live database until the restore is confirmed: `docker compose exec -T postgres psql -U reeve -d postgres -c "ALTER DATABASE reeve RENAME TO reeve_before_restore"`, then `docker compose exec -T postgres createdb -U reeve -O reeve reeve`. The rename refuses while anything is connected, and when `reeve_before_restore` exists already (a leftover of an earlier restore: drop it first only if you are sure you no longer need it); `docker compose exec -T postgres psql -U reeve -d postgres -c "SELECT pid, application_name, client_addr FROM pg_stat_activity WHERE datname = 'reeve'"` shows who is connected. The kept copy needs disk for two databases until step 9.
4. `docker compose exec -T postgres pg_restore -U reeve -d reeve --no-owner --exit-on-error < reeve-<stamp>.dump`. It stops at the first error instead of restoring part of the database. After a failure, drop only the new, half-restored database (`docker compose exec -T postgres dropdb -U reeve reeve`; `reeve_before_restore` stays) and go back to `createdb` in step 3: a second restore into a database that is no longer empty fails on the first table that exists. If the restore cannot be made to work, drop the new `reeve` and rename `reeve_before_restore` back to `reeve`.
5. Check the restored data with the server still stopped: `docker compose run` starts a one-off server container that publishes no port and runs one command.

       restored=$(mktemp)    # a fresh file, mode 0600: the export holds every user's email
       at=$(sed -n 's/^  "exported_at": "\(.*\)",$/\1/p' reeve-<stamp>.json)    # urgency is computed at exported_at
       at_arg=(--at "$at")    # an image from before urgent marks has no --at (and computes no urgency): omit it
       docker compose run --rm --no-deps -T server export --help | grep -q -- '--at ' || at_arg=()
       docker compose run --rm --no-deps -T server export "${at_arg[@]}" > "$restored"
       diff <(grep -v '^  "exported_at": ' reeve-<stamp>.json) <(grep -v '^  "exported_at": ' "$restored") && echo restored data matches
       rm -f "$restored"

   It prints `restored data matches` when the restored instance holds the same data as the export taken with the dump. An entry written between the dump and its export shows up as a difference. If `export` refuses with "run `reeve-server migrate` first", the image is newer than the dump: run step 6 first, then this check, and expect only the fields the newer server adds. The comparison needs only `grep` and `diff`; `jq` is not required.
6. `docker compose run --rm --no-deps server migrate` (a newer image applies only the migrations newer than the dump; the same image applies nothing).
7. End every MCP connection, with the server still stopped: `docker compose run --rm --no-deps server connections-revoke-all`. A restore rewinds refresh tokens: one that was used after the dump is unused again, and the newer one the app holds is unknown. The command revokes every live connection, writes a `connection_revoked` entry for each (reason `restored`, by `operator`) and prints `revoked <n> connections`. People connect their apps again; each ended connection is a `connection_revoked` entry with reason `restored` in the activity log, and its owner sees it under "Connected apps" on the Tokens page as ended by a restore. It needs a server image with MCP sign-in; an older image has no such command and no connections to end.
8. `docker compose start server`.
9. Once the restored instance is confirmed (people sign in, the board shows the expected stories), drop the kept copy: `docker compose exec -T postgres dropdb -U reeve reeve_before_restore`, and start the decision check again: `sudo systemctl start reeve-decision-check.timer`.

Without compose (a PostgreSQL 16 client; the password in `~/.pgpass`, and a `<database_url>` without it, so it stays out of the process list): read the whole archive with `pg_restore -f /dev/null < reeve-<stamp>.dump`, stop the server, `psql -d postgres -c "ALTER DATABASE <name> RENAME TO <name>_before_restore"` and `createdb -O <owner> <name>`, `pg_restore -d "<database_url>" --no-owner --exit-on-error < reeve-<stamp>.dump`, run `reeve-server --config <reeve.toml> export --out <fresh name>` and compare as in step 5, run `reeve-server migrate`, run `reeve-server --config <reeve.toml> connections-revoke-all`, start the server, and drop `<name>_before_restore` once the restored instance is confirmed (it needs disk for two copies until then).

### Rehearse the restore

Before cut-over, the operator and then a second named person each run this once on the real host. It restores into a scratch database beside the live one and never touches `reeve`.

1. Stop the scheduled decision check, which writes every ten minutes and would otherwise land between the dump and the export: `sudo systemctl stop reeve-decision-check.timer` (and wait while `systemctl is-active reeve-decision-check.service` says `activating`: a run is under way; `inactive` or `failed` means none is). At a quiet moment, take a backup (`scripts/backup.sh <directory>`), then start the timer again: `sudo systemctl start reeve-decision-check.timer`.
2. Run `scripts/restore-rehearsal.sh <directory>/reeve-<stamp>.dump <directory>/reeve-<stamp>.json` from the repository directory holding `docker-compose.yml`. It creates `reeve_rehearsal` (it refuses when that database exists, and refuses the name `reeve`; `REEVE_REHEARSAL_DB` picks another name), restores the dump into it, exports it offline, compares it with the backup's export apart from `exported_at`, and drops the scratch database on exit, also after a failure. The offline export runs with `--at` set to the backup export's `exported_at`: urgency is computed at `exported_at` (an urgent mark's staleness and age are computed at that instant), so the restored document is computed at the same instant and a mark that turned stale or aged since the backup does not show as a difference. A server image from before urgent marks has no `--at`: the script reads `export --help` first and leaves `--at` out when it is not listed (that image computes no urgency). Exit status 0: the documents match and the scratch database is gone. 1: they differ, and the diff is printed; an entry written between the dump and the export is the only acceptable difference, so take the backup again at a quieter moment. 2: refused, or a step failed, the final drop included (the message says which; drop `reeve_rehearsal` by hand if it says so).
3. Record the date, the dump's file name and who ran it in the team's runbook log.

By hand, the script runs:

    docker compose exec -T postgres createdb -U reeve -O reeve reeve_rehearsal
    docker compose exec -T postgres pg_restore -U reeve -d reeve_rehearsal --no-owner --exit-on-error < reeve-<stamp>.dump
    restored=$(mktemp)    # a fresh file, mode 0600
    at=$(sed -n 's/^  "exported_at": "\(.*\)",$/\1/p' reeve-<stamp>.json)
    docker compose exec -T server reeve-server export --database reeve_rehearsal --at "$at" > "$restored"
    diff <(grep -v '^  "exported_at": ' reeve-<stamp>.json) <(grep -v '^  "exported_at": ' "$restored")
    rm -f "$restored"
    docker compose exec -T postgres dropdb -U reeve reeve_rehearsal

`--database` reads another database on the server the configuration names, with the configuration's user and password, so no password goes on the command line. The rehearsal runs beside the live server (`exec`, not `run`): it reads the live database only through the dump.
