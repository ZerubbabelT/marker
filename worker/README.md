# marker-share

The Cloudflare Worker that hosts marker's public share links. When you click Share publicly, marker uploads the share page to `PUT /s/<token>`, and anyone with the link reads it at `GET /s/<token>`, even while your laptop is off. Edits go up within 3 seconds. Stop sharing sends `DELETE`. A link with an expiry reads as 404 once that time passes.

Pages are stored in the R2 bucket `marker-shares`. R2 is strongly consistent, so a viewer who reloads sees the latest upload right away.

## Deploy

R2 has to be enabled once in the Cloudflare dashboard (R2 → Enable). Then:

```sh
cd /home/zeru/Projects/marker/worker
npx wrangler login
npx wrangler r2 bucket create marker-shares
openssl rand -hex 32                     # your upload secret; keep it for the last step
npx wrangler secret put UPLOAD_SECRET    # paste the secret
npx wrangler deploy                      # prints the Worker URL
```

Then tell marker where the Worker is. Put the URL on the first line and the secret on the second:

```sh
printf 'https://marker-share.<you>.workers.dev\n<secret>\n' > ~/.local/share/marker/share-host.txt
```

## Limits

The free R2 plan covers 10 GB and 1 million uploads a month. A design with photos is a few MB per upload, because images are embedded in the page.
