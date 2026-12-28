# Save from an iPhone

A Shortcut in the share sheet sends the address of a page to your server, or from Safari the page itself. The phone must reach the server: use its public address with HTTPS, or your home network or a VPN.

First make a key for it. In Margin, go to Settings, Account, API tokens and choose "New token". Leave it at "Add only", which is all that a Shortcut needs. Copy the token, because Margin shows it only once. You can revoke it in the same place.

The token is in the Shortcut as plain text, so it can do very little. With it, someone can:

- add a link to your library, with a location and tags, at most 120 in 15 minutes
- in that way, make your server read a page at a public address
- add a page with content of their choice, under any address, at most 30 in 15 minutes and 5 MB each. Your server then also loads its pictures. For an address on Hacker News it also reads the discussion there
- in that way, replace the page of a link that failed to load. It keeps its place, its tags and your note (a copy from a web archive also moves it to the top and adds tags), but the page also sets its title, author, site name, excerpt, image and date, except what you edited. If the link has a public link, that page shows the new title, author, site and date
- see the name that you gave the token

Nothing else. Such a token cannot read or delete what is in your library, it cannot change a document that Margin has read, and no answer says if a link was there already.

## Build the Shortcut

Then build the Shortcut on the phone. The names can differ a little between versions of iOS.

1. Open the Shortcuts app and make a new shortcut. Name it "Save to Margin".
2. Open its details (the "i" button) and turn on "Show in Share Sheet". The shortcut now starts with "Receive ... input from Share Sheet". Choose URLs only.
3. Add the action "Get Contents of URL". As the URL, type `https://your-server/api/v1/documents`. A Shortcut with the older address `/api/documents` keeps working.
4. Open the options of that action (the arrow) and set:
   - Method: `POST`
   - Headers: `Authorization` with the value `Bearer <token>` (the word Bearer, a space, then your token), and `Content-Type` with the value `application/json`
   - Request Body: `JSON`, with one text field. Its key is `url` and its value is the variable "Shortcut Input".
5. Optional: add the action "Show Notification" with the variable "Contents of URL", to see the answer of the server.

To save a page, tap Share in Safari or another app and choose "Save to Margin". The answer is `{"saved":true}`, also when the page was in your library before. In that case nothing changes: the page keeps its place, and a page that Margin could not read is not tried again. For that, save it in the app or choose Retry there. "This API token does not work" means that the token is wrong or revoked.

## Send the page itself

Some pages show your server a captcha or a sign-in, and show you the article. From Safari, the Shortcut can send the page as Safari has it, so the server does not have to fetch it. From other apps it still sends the address. The page goes to your server as you see it, also what only you can see when you are signed in to a site.

Once on the phone: Settings, Apps, Shortcuts, Advanced, and turn on "Allow Running Scripts". Without it, the Shortcut stops with "this action is a scripting action".

Then change the Shortcut from above:

1. In its first action, "Receive", choose "Safari web pages" and "URLs".
2. Add "Get Type" as the second action. It reads "Get type of Shortcut Input".
3. Add "If" below it, with the variable "Type", the condition "contains" and the text `Safari`. "Otherwise" and "End If" come with it.
4. Between "If" and "Otherwise", add "Run JavaScript on Web Page" with "Shortcut Input" as the web page, and this script in place of the example:

   ```js
   var d = document.documentElement.cloneNode(true);
   d.querySelectorAll('script:not([type="application/ld+json"]),style,svg,iframe,link[rel=stylesheet]').forEach(function (e) { e.remove(); });
   completion({ url: location.href, title: document.title, html: '<!DOCTYPE html>' + d.outerHTML });
   ```

5. Below it, add "Get Dictionary from Input". It reads "Get dictionary from JavaScript Result".
6. Below that, add a second "Get Contents of URL", with the URL `https://your-server/api/v1/documents/html` and these options:
   - Method: `POST`
   - Headers: `Authorization` with the value `Bearer <token>`, as in the first one
   - Request Body: `File`, and as the file the variable "Dictionary"
7. Drag the "Get Contents of URL" from before, the one that sends the address, between "Otherwise" and "End If".

The first time, iOS asks if the Shortcut may send the page to your server: choose "Always Allow". It also asks for each new site if the Shortcut may run its script there.

What to know:

- The answer is `{"saved":true}` here too. A page that Margin has read stays as it is. If Margin stored a captcha page as the article before, move that document to the Trash first, then share the page again. A link that failed to load is filled in with the page that you send, and keeps its place and its tags.
- A page from archive.today or the Wayback Machine becomes the article with the address of the original. The address of the archive is in the Info panel as "Read from", and saving either address again finds the same document. If the archive shows you its captcha and you share that, the document fails. Pass the captcha and share the page again: it is filled in.
- A page can have 5 MB after the script took out its scripts and styles. For a larger one the answer is "This page is too large".
- For a discussion on Hacker News the server still asks the site, so that it has all comments and not only those that the phone loaded.

Checked in the iOS simulator: that "Get Type" says "Safari Web Page" for a page shared from Safari, and that a dictionary sent as "File" arrives as JSON. The simulator does not run the script action, so the whole Shortcut was not run there.

## When it does not work

- **"Your session has ended. Sign in again."** The header did not arrive. Most often the key has a space after `Authorization`, which the keyboard adds when you tap a suggestion, and iOS then leaves the header out without a word. Delete the space. The server log has a line for each refused request that says what the header looked like, without its value.
- **"The network connection was lost."** The request did not reach the server. If the server is behind Cloudflare, turn off "HTTP/3 (with QUIC)" for the domain there.

If a proxy with its own sign-in page is in front of the server, such as Cloudflare Access, the Shortcut cannot pass it without a rule for that.

See [REVERSE-PROXY.md](REVERSE-PROXY.md) for what a proxy must let through.

## The same from a script

```bash
curl -X POST https://your-server/api/v1/documents \
  -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' \
  -d '{"url": "https://example.com/article"}'
```

`location` (`inbox`, `later`, `shortlist` or `archive`) and `tags` (a list of names) are optional fields. To test a token without saving anything, send `GET /api/v1/token` with the same `Authorization` header: the answer has the name of the token and what it can do.
