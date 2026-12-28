# Margin for Chrome

Saves the page you are looking at to your Margin server, as the browser shows it. This also works for pages behind a login and pages that a script builds, which the server cannot fetch by itself.

It needs a Margin server with the route `POST /documents/html` of the API. Update an older server first. It calls the API at `/api/v1`, and at `/api` on a server from before there were versions.

## Load it in Chrome

It is not in the Chrome Web Store yet.

1. Open `chrome://extensions`.
2. Turn on Developer mode (top right).
3. Click Load unpacked and choose this folder, `extension/`.
4. Pin Margin in the extensions menu, so that its icon stays visible.

After an update of the code, click the reload button of the extension on the same page.

## Use it

The first time, click the icon and sign in with the address of your server, your email address and your password. The page in the tab is saved after that.

From then on, click the icon or press `Alt+Shift+S` (`Option+Shift+S` on a Mac). The page is saved to the Inbox at once, and you can move it to Later or Archive. Keep the popup open until it says that the page is saved: Chrome stops the request when it closes. To change the shortcut, open `chrome://extensions/shortcuts`.

- A page that is in Margin already is not read again, so your highlights stay in place. If Margin could not read it before, it reads the page that you send now.
- For a discussion on Hacker News, the server fetches all its comments from the site. It uses the page that you send only if the site does not give them. If it cannot store the discussion at that moment, it asks the site again later.
- Pages of Chrome itself, the Chrome Web Store, PDFs and pages over 10 MB cannot be saved.
- "Saved" means that the server has the page. It finds the article in it a moment later. If it finds none, the document in Margin says so.

## What it sends and stores

- When you open the popup, and only then, it reads the address, the title and the HTML of the page in the active tab, and sends them to your server. The HTML can have private things in it, such as your name on a page behind a login. The server keeps the article and deletes the rest.
- Images are not sent. The server fetches them itself, so images that need a login can be missing.
- It stores the address of the server and a session token in Chrome. It does not store your password. "Sign out" ends the session. You can also end it in Margin, in Settings, where it is called "Chrome extension".
- It talks to no other server.

It asks for three permissions: `activeTab` (the page in the tab where you use it), `scripting` (to read that page) and `storage` (the address and the token).

## Work on it

There is no build step. `api.js` calls the server, `browser.js` has everything that needs `chrome.*`, and `popup.js` is the popup.

To see the popup without loading the extension, serve this folder and open it with a stub of `browser.js`:

```bash
python3 -m http.server 8766 --bind 127.0.0.1 --directory extension
# http://127.0.0.1:8766/popup.html?stub=1
```

`&page=empty`, `large`, `bytes`, `pdf`, `file` or `chrome` tries other pages. See `stub.js`. The extension does not use that file.
