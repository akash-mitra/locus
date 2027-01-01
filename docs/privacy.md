# Locus privacy notice

This notice covers the free hosted Locus service operated by [the Locus maintainer](https://github.com/akash-mitra). Locus stores the information you enter in your vault. You decide which assistants can read it.

## Google sign-in

When you select **Continue with Google**, Google receives your sign-in request and sends an authorization code back to Locus. Locus exchanges the code for an identity token. The requested permissions are `openid`, `email` and `profile`. The token can include your email address, email verification status, a stable account identifier, your name and a profile photo URL.

Locus stores your display name and photo URL with your browser session to show them in the account menu. Your browser loads the photo from Google. These details stay outside your vault and agent grants. Signing out removes the session. Expired sessions are cleared during subsequent sign-ins.

Locus verifies the token and requires a verified email address. It stores a one-way hash of your Google account identifier to find your vault when you return. Locus discards the Google tokens after sign-in and keeps your email address out of the vault unless you enter it yourself. The sign-in flow requests no access to Gmail, Drive, contacts or calendars.

Locus uses this Google account information to identify you and sign you in. Connected assistants receive only the vault information you authorize. Google explains how it handles sign-in requests in its [privacy policy](https://policies.google.com/privacy).

## What Locus stores

- **Your vault** contains the values you enter, their labels, earlier versions, source notes and sharing settings. Editing a value keeps its earlier versions.
- **Agent records** contain the names you give your assistants, their permissions, activity times and token hashes. Locus shows each new agent token once.
- **Access logs** record the time, actor, action, result, count and internal record IDs. These entries omit values, paths and tokens. You can inspect them in **Access logs**.
- **Browser sessions** use a temporary cookie during Google sign-in and a separate session cookie afterward. The sign-in cookie expires after ten minutes. A Locus session lasts eight hours. The server stores a hash of the session token.

## Hosting and access

The hosted service uses Amazon Web Services to run the application and store the database. Each account has a separate encrypted vault. The service operator controls the master key, and the application uses it to open your vault when it processes a request. People with access to both the key and the database could read the vault.

The database stores account and credential hashes separately from the encrypted vault so Locus can find the right vault for each request. Session and agent credentials are checked before access.

When an assistant reads a value, its provider can receive and retain that value. Review the provider's privacy settings before sharing. A grant for a whole dimension covers future additions too. Choose an individual key to share just one value.

## Your choices

- **Stop future reads** by revoking the agent under **Agents**. You can also revoke individual grants. Check for other active grants that cover the same value.
- **Delete a value** from the dashboard to remove it and its history from the active vault. Access log entries remain. Deleting a value or revoking access cannot retrieve copies already sent to an assistant.
- **Sign out** to end the current browser session. Agent access continues until you revoke it or the grants expire.
- **Ask about your data or request account deletion** by contacting [the Locus maintainer](contact.md). Use a private contact method for account details. Keep tokens and vault contents out of your message.

The application log group retains operational logs for 14 days. The database server retains automated backups for seven days. Deleted data can remain in backups until they expire.

[Terms of use](terms.md) · [Report a security issue privately](https://github.com/akash-mitra/locus/security/advisories/new)
