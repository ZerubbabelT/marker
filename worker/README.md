# marker-share

The Cloudflare Worker that hosts marker's public share links. Create public link uploads the share page to `PUT /s/<token>`, and anyone with the link reads it at `GET /s/<token>`, even while your laptop is off. The page changes only when you click Publish edits, which uploads it again to the same address. Stop sharing sends `DELETE`.

Viewers leave comments with `POST /s/<token>/comments`. They wait here, visible to other viewers, and marker adds them to the file when you open it, pick the Comment tool, publish or stop sharing. Publishing bakes them into the page and removes them from here. Stopping a link leaves them here until marker has them all.

Everything is stored in the KV namespace whose id is pinned in `wrangler.toml`. To try it locally: `npx wrangler dev --var UPLOAD_SECRET:test`.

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

- KV's free plan allows 1,000 writes a day. Each publish and each comment is one.
- It also allows 1,000 list calls a day. Each page view, comment and check for comments is one.
- An update, or someone else's comment, can take up to a minute to reach viewers in other regions.
- Each link takes about 10 comments a minute, and holds 100 until you publish again.
