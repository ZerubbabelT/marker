// GET /s/<token>: the uploaded page. GET and POST /s/<token>/comments: the comments viewers left since the
// designer last published, and leaving one. Everything else needs `Authorization: Bearer <UPLOAD_SECRET>`.
const SHARE = /^\/s\/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})(\/comments)?$/;
const FONT = /^\/share-font\/([\w-]+\.ttf)$/;
// Comments waiting per link. Also the most a stranger with the link can write before the designer publishes again.
const MAX_WAITING = 100;

export default {
  async fetch(req, env) {
    const url = new URL(req.url);
    const font = url.pathname.match(FONT);
    if (font && req.method === 'GET') {
      const r = await env.FONTS.fetch(new URL('/' + font[1], url));
      const headers = new Headers(r.headers);
      headers.set('Cache-Control', 'public, max-age=31536000, immutable');
      return new Response(r.body, { status: r.status, headers });
    }
    const [, token, comments] = url.pathname.match(SHARE) || [];
    if (!token) return new Response('Not found', { status: 404 });
    if (comments && req.method === 'GET') {
      // A stopped link shows its comments to nobody but marker, which still has to collect them.
      const allowed = (await authorized(req, env)) || (await isShared(env, token));
      return allowed ? json(await waiting(env, token)) : json({ error: 'This share link was stopped.' }, 404);
    }
    if (comments && req.method === 'POST') return addComment(req, env, token);
    if (!comments && (req.method === 'GET' || req.method === 'HEAD')) {
      const html = await env.SHARES.get(token);
      if (html === null) return new Response('This share link was stopped or never existed.', { status: 404 });
      return new Response(req.method === 'HEAD' ? null : html, {
        headers: { 'Content-Type': 'text/html; charset=utf-8', 'Cache-Control': 'no-cache', 'X-Robots-Tag': 'noindex' },
      });
    }
    if (!(await authorized(req, env))) return new Response('Unauthorized', { status: 401 });
    if (!comments && req.method === 'PUT') {
      await env.SHARES.put(token, await req.text());
      return new Response(null, { status: 204 });
    }
    if (req.method === 'DELETE') {
      // Stopping a link leaves its comments: marker may not have seen the newest ones yet, and deletes them by id.
      const keys = comments ? (await req.json()).map(id => key(token, id)) : [token];
      await Promise.all(keys.map(k => env.SHARES.delete(k)));
      return new Response(null, { status: 204 });
    }
    return new Response('Method not allowed', { status: 405 });
  },
};

// One KV entry per comment, so two people commenting at once can't overwrite each other.
const key = (token, id) => `c:${token}:${id}`;
const waitingKeys = async (env, token) => (await env.SHARES.list({ prefix: key(token, '') })).keys.map(k => k.name);

async function isShared(env, token) {
  const page = await env.SHARES.get(token, 'stream');
  await page?.cancel();
  return !!page;
}

async function waiting(env, token) {
  const keys = await waitingKeys(env, token), out = [];
  // A bulk read takes at most 100 keys.
  for (let i = 0; i < keys.length; i += 100) out.push(...(await env.SHARES.get(keys.slice(i, i + 100), 'json')).values());
  return out.filter(Boolean).sort((a, b) => a.at - b.at);
}

async function addComment(req, env, token) {
  // A JSON body makes browsers ask first (CORS), so another site can't post through a visitor.
  if (!req.headers.get('Content-Type')?.startsWith('application/json')) return json({ error: 'Send JSON.' }, 415);
  if (!(await env.COMMENT_RATE.limit({ key: token })).success) return json({ error: 'Too many comments at once. Try again in a minute.' }, 429);
  if (!(await isShared(env, token))) return json({ error: 'This share link was stopped.' }, 404);
  const c = check(await req.json().catch(() => null));
  if (!c) return json({ error: "That comment couldn't be saved." }, 400);
  if ((await waitingKeys(env, token)).length >= MAX_WAITING) return json({ error: "This design has too many new comments. The designer needs to read them first." }, 429);
  await env.SHARES.put(key(token, c.id), JSON.stringify(c));
  return json(c, 201);
}

// Only these fields are kept. marker checks them again before they reach the file.
function check(m) {
  const text = str(m?.text).trim(), name = str(m?.author).trim(), page = str(m?.page), node = str(m?.node);
  // A name is optional. "You" is how the app shows the designer's own comments, so nobody else gets it.
  const author = !name || name.toLowerCase() === 'you' ? 'Guest' : name;
  if (!text || text.length > 2000 || author.length > 60) return null;
  if (!page || page.length > 64 || node.length > 64 || !Number.isFinite(m.x) || !Number.isFinite(m.y)) return null;
  const id = 'c' + crypto.randomUUID().replaceAll('-', '');
  return { id, page, node: node || undefined, x: m.x, y: m.y, text, author, at: Math.floor(Date.now() / 1000) };
}
const str = v => (typeof v === 'string' ? v : '');

const json = (v, status = 200) => Response.json(v, { status, headers: { 'Cache-Control': 'no-store' } });

async function authorized(req, env) {
  if (!env.UPLOAD_SECRET) return false;
  const enc = new TextEncoder();
  const [a, b] = await Promise.all(
    [req.headers.get('Authorization') || '', `Bearer ${env.UPLOAD_SECRET}`].map(s => crypto.subtle.digest('SHA-256', enc.encode(s))),
  );
  return crypto.subtle.timingSafeEqual(a, b);
}
