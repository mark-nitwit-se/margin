# A reverse proxy in front of Margin

Margin speaks plain HTTP. To use it over the internet, put a reverse proxy with HTTPS in front of it. The examples are for a proxy on the same machine as Margin, and for the name `margin.example.com`.

## Settings of Margin

In `.env`:

```
APP_PORT=127.0.0.1:3030
MARGIN_TRUST_PROXY=true
```

Then `docker compose up -d`.

- `APP_PORT=127.0.0.1:3030` lets only this machine reach the port, so nobody can go around the proxy. If the proxy runs on another machine, or in a container, it needs an address that it can reach: keep the port open to it and to nobody else.
- `MARGIN_TRUST_PROXY=true` is for **exactly one** proxy that sets `X-Forwarded-For`. Margin counts wrong passwords for each visitor, and takes the last address in that header. Without the setting, all visitors count as one. With it, but without a proxy, a visitor can write any address there. With two proxies in a row, the last address is that of the first proxy, so all visitors count as one again.

Margin needs a name of its own, such as `margin.example.com`. It does not work in a folder of another site, such as `example.com/margin`.

## What must pass through

| What | Why |
| --- | --- |
| The header `Authorization` | Every request of a person who is signed in, and every API token, is in it. There are no cookies. A proxy that uses this header for a sign-in of its own (basic authentication) breaks Margin. |
| `GET`, `POST`, `PUT`, `PATCH`, `DELETE` and `OPTIONS` | The browser asks with `OPTIONS` before the desktop app or the extension sends something. Margin answers it and sets the CORS headers: do not add your own. |
| Uploads up to 500 MB, and imports up to 2 GB | A PDF can have 500 MB. The ZIP with the content of a Readwise Reader import can have 2 GB, and its list 50 MB. If the proxy allows less, Margin shows "Request failed (413)". |
| `GET /api/v1/events` as it comes, and for up to an hour | The stream that tells a device at once about a change on another one. Margin sends something every 25 seconds. If the proxy holds the stream back or ends it, nothing breaks, but changes on other devices show only after up to 30 seconds. |
| The errors of Margin as they are | They are JSON, and the app reads them. An error page of the proxy in place of a 401 or a 404 looks to the app like a server that is not there. |
| `/s/` without a sign-in page | Public links, for people without an account. |

Old clients use `/api` in place of `/api/v1`, for every route. Pass on the whole address and choose nothing by path, except for the rules below.

**The log of the proxy.** The address of a public link (`/s/<secret>`) is all that somebody needs to open the page, and it is in the log of a proxy that writes one. So keep `/s/` out of the log, or keep the log private. A download (`/api/v1/exports/download`) has a ticket in its address too, but it works only once and for 60 seconds.

**A sign-in page of the proxy**, such as Cloudflare Access or Authelia. It is not necessary: Margin has accounts. If you want one, public links need a rule that lets `/s/` through, and the iPhone Shortcut, the command line tool, the desktop app, the extension and scripts cannot pass the sign-in page without a rule for `/api/`.

## Caddy

```
margin.example.com {
	reverse_proxy 127.0.0.1:3030
}
```

That is all. Caddy gets the certificate, sets `X-Forwarded-For`, has no limit on uploads, passes a stream on as it comes, and writes no log of requests unless you turn it on.

## nginx

```nginx
server {
    listen 443 ssl;
    server_name margin.example.com;
    ssl_certificate     /etc/letsencrypt/live/margin.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/margin.example.com/privkey.pem;

    # The default is 1 MB. An import can have 2 GB and its list.
    client_max_body_size 2200m;

    proxy_http_version 1.1;
    proxy_set_header Host $host;
    # Adds the address of the visitor at the end, where Margin looks for it.
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;

    location / {
        proxy_pass http://127.0.0.1:3030;
        # An upload goes to Margin at once, and not first to the disk of nginx.
        proxy_request_buffering off;
        proxy_read_timeout 300s;
    }

    location ~ ^/api/(v1/)?events$ {
        proxy_pass http://127.0.0.1:3030;
        proxy_buffering off;
        proxy_read_timeout 1h;
    }

    # Whoever reads the address of a public link can open it.
    location /s/ {
        proxy_pass http://127.0.0.1:3030;
        access_log off;
    }
}
```

## Cloudflare tunnel

Let the tunnel point at `http://127.0.0.1:3030`, and set `MARGIN_TRUST_PROXY=true` as above, if there is no other proxy between `cloudflared` and Margin.

- **Uploads:** Cloudflare refuses a request over 100 MB on its Free and Pro plans. Add larger PDFs and imports over your home network.
- **The iPhone Shortcut:** if it says "The network connection was lost", turn off "HTTP/3 (with QUIC)" for the domain.
- **Cloudflare Access:** see "A sign-in page of the proxy".
- Cloudflare sees everything that goes through, also the text of your library.

## Check it

```bash
curl https://margin.example.com/api/v1          # {"name":"Margin","api":1, ...}
```

Then sign in, upload a PDF of more than 1 MB, and open Margin on two devices. If you move a document on one, it moves on the other within about a second. If that takes half a minute, the stream does not get through.

## Where this comes from

- **Read in the code of Margin:** the headers and routes, the limits (500 MB, 2 GB and 50 MB), what the stream sends (a sign of life every 25 seconds, an end after an hour, `Cache-Control: no-transform`, and `X-Accel-Buffering: no`, which tells nginx not to hold it back), the last entry of `X-Forwarded-For`, how the app reads errors, and that `/s/` needs no sign-in.
- **Usual practice, not tried with Margin:** the examples for Caddy, nginx and Cloudflare, and what these programs do by default. If something here is wrong for your version, please say so in an issue.
