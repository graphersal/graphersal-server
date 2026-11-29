# Deploying server.graphersal.dev

The site of graphersal-server is static: the promo page (`site/`) at
`https://server.graphersal.dev/` and the book (`book/`) at `https://server.graphersal.dev/docs/`.
It is served by nginx on the web server that also serves `graphersal.dev`, from
`/var/www/graphersal/server/`, owned by the `deploy` user.

## A deploy

```bash
deploy/build-site.sh        # target/site/: site/ + mdbook build book -> docs/
deploy/deploy.sh            # rsync to the ssh host alias graphersal-web (user deploy)
```

Deploy the book of the latest release, not of an unreleased `main`: check out the release tag
first when `main` documents features that are not released yet.

## The web server (once)

As root on the web server, with this repository's `deploy/nginx-graphersal-server.conf`:

```bash
install -d -o deploy -g deploy /var/www/graphersal/server /var/www/graphersal/server/docs
cp nginx-graphersal-server.conf /etc/nginx/sites-available/graphersal-server
ln -sf /etc/nginx/sites-available/graphersal-server /etc/nginx/sites-enabled/graphersal-server
nginx -t && systemctl reload nginx
certbot --nginx --non-interactive --agree-tos --redirect --cert-name graphersal-server -d server.graphersal.dev
```

The DNS name `server.graphersal.dev` (A and AAAA records) points at the web server before
certbot runs. certbot adds the HTTPS server block and the redirect from HTTP to the site file,
and its timer renews the certificate.
