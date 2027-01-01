# Run Locus with Google accounts

Hosted mode gives each Google account its own vault. The first sign-in creates the account. Sign in again with the same Google account to reopen it. The server uses Google's stable account identifier and requires a verified email address.

Use a dedicated PostgreSQL database, a Google OAuth web client and an HTTPS reverse proxy. The example below runs all three application components on your machine, with Google handling sign-in over the internet. For a public service, replace `https://localhost:9443` with your HTTPS domain everywhere.

## 1. Set up Google sign-in

1. Create a Google Cloud project. In **Google Auth Platform**, configure **Branding** and **Audience**. For a local test, choose **External** and add your Google account as a test user.
2. Under **Clients**, create an OAuth client of type **Web application**. Add this exact authorized redirect URI:

   ```text
   https://localhost:9443/auth/google/callback
   ```

3. Save the client ID and client secret in a secret manager. Locus requests `openid email profile` and uses a server-side authorization code exchange. The dashboard starts sign-in at `/auth/google`.
4. For public signup, use a separate production client, register the production callback, configure your public branding and complete Google's publishing requirements for an external audience.

[Google OpenID Connect setup](https://developers.google.com/identity/openid-connect/openid-connect) · [Google OAuth policies](https://developers.google.com/identity/protocols/oauth2/policies)

## 2. Prepare the database and key

Create an empty PostgreSQL database for Locus. Give its application role permission to connect and create tables and indexes in its schema. Locus creates its schema on startup. Remote connections require TLS and a valid server certificate. For a private database CA, set `LOCUS_DATABASE_CA` to the path of its PEM certificate bundle.

Generate a **new key once** for this deployment. Save the 64-character hex value in a secret manager and back it up separately from the database.

```sh
openssl rand -hex 32
```

Every replica and restart must use the same key. Losing it makes the vaults unreadable. Keep the Google client credentials consistent across replicas too.

## 3. Start a local test

From the repository root, build the service with the [source prerequisites](../README.md#build-from-source):

```sh
cargo build --locked --release --bin locusd
```

Set these variables in the server process. The sample database configuration uses a local Unix socket. Adjust its directory, user and database for your installation.

```sh
export LOCUS_URL=https://localhost:9443
export LOCUS_BIND=127.0.0.1:8080
export LOCUS_DATABASE_URL='host=/tmp user=locus dbname=locus'
```

Supply `LOCUS_MASTER_KEY`, `LOCUS_GOOGLE_CLIENT_ID` and `LOCUS_GOOGLE_CLIENT_SECRET` from your secret manager. For a local test in Bash or Zsh, you can enter them without recording the values in shell history:

```sh
for name in LOCUS_MASTER_KEY LOCUS_GOOGLE_CLIENT_ID LOCUS_GOOGLE_CLIENT_SECRET; do
  printf '%s: ' "$name"
  read -rs "$name"
  printf '\n'
  export "$name"
done
./target/release/locusd hosted
```

In a second terminal, start an HTTPS proxy. This example uses [Caddy's local HTTPS](https://caddyserver.com/docs/automatic-https#local-https):

```sh
caddy reverse-proxy --from https://localhost:9443 --to 127.0.0.1:8080
```

Trust the local certificate authority in your browser and open [https://localhost:9443](https://localhost:9443). For a public service, use a publicly trusted certificate. Keep the HTTP backend private. Forward the original Host, Origin, cookies and Authorization headers. Preserve the callback query string during forwarding and omit it from access logs.

## 4. Check isolation

1. Sign in with Google and add a test parameter. Sign out, sign back in and confirm the value persists.
2. In a separate browser profile, sign in with another authorized Google account. Its new vault should be empty. Create a parameter with the same key and a different value.
3. Return to the first account and verify its original value. Follow the [client guide](clients.md) to create an agent, grant one key and verify access. Revoke the grant and confirm the next request fails.

Hosted sessions last eight hours. Agents use separate bearer tokens and read-only grants. Google sign-in covers the dashboard. Use the dashboard for account management and the [CLI](cli.md) with an agent token for permitted reads.

## Storage and recovery

Locus stores one encrypted SQLCipher snapshot per account in PostgreSQL. The 8 MiB limit includes history and access logs. Requests for one account run in sequence, and each request can update the snapshot. Plan capacity for database traffic, temporary disk space and backups. Keep the temporary directory writable by the application.

Back up PostgreSQL and the master key. Test restores in an isolated environment. A restored database can contain old sessions, grants and agent credentials. Review access before bringing it online.

To run the isolation and concurrency tests, use a **disposable** database. Tests create records in it.

```sh
LOCUS_TEST_DATABASE_URL='host=/tmp user=locus dbname=locus_test' \
  cargo test --locked --lib hosted::storage -- --ignored
```
