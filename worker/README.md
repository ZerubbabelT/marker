# marker-share

The Cloudflare Worker that hosts marker's public share links. When you click Share publicly, marker uploads the share page to `PUT /s/<token>`, and anyone with the link reads it at `GET /s/<token>`, even while your laptop is off. After an edit, marker uploads the page again once editing has paused for 60 seconds. Stop sharing sends `DELETE`.

Pages are stored in the KV namespace whose id is pinned in `wrangler.toml`.

## Deploy

```sh
cd /home/zeru/Projects/marker/worker
npx wrangler login
openssl rand -hex 32                     # your upload secret; keep it for the last step
npx wrangler secret put UPLOAD_SECRET    # paste the secret
npx wrangler deploy                      # prints the Worker URL
```

On a different Cloudflare account, delete the `id` line in `wrangler.toml` and `deploy` creates a new namespace.

Then tell marker where the Worker is. Put the URL on the first line and the secret on the second:

```sh
printf 'https://marker-share.<you>.workers.dev\n<secret>\n' > ~/.local/share/marker/share-host.txt
```

## Limits

KV's free plan allows 1,000 writes a day. Each upload is one write, and the 60-second quiet time keeps a day of editing well under that. A change can take up to a minute to reach viewers in other regions.
