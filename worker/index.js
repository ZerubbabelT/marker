// GET /s/<token>: the uploaded page. PUT and DELETE need `Authorization: Bearer <UPLOAD_SECRET>`.
const TOKEN = /^\/s\/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$/;
const FONT = /^\/share-font\/([\w-]+\.ttf)$/;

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
    const token = url.pathname.match(TOKEN)?.[1];
    if (!token) return new Response('Not found', { status: 404 });
    if (req.method === 'GET' || req.method === 'HEAD') {
      const html = await env.SHARES.get(token);
      if (html === null) return new Response('This share link was stopped or never existed.', { status: 404 });
      return new Response(req.method === 'HEAD' ? null : html, {
        headers: { 'Content-Type': 'text/html; charset=utf-8', 'Cache-Control': 'no-cache', 'X-Robots-Tag': 'noindex' },
      });
    }
    if (!(await authorized(req, env))) return new Response('Unauthorized', { status: 401 });
    if (req.method === 'PUT') {
      await env.SHARES.put(token, await req.text());
      return new Response(null, { status: 204 });
    }
    if (req.method === 'DELETE') {
      await env.SHARES.delete(token);
      return new Response(null, { status: 204 });
    }
    return new Response('Method not allowed', { status: 405 });
  },
};

async function authorized(req, env) {
  if (!env.UPLOAD_SECRET) return false;
  const enc = new TextEncoder();
  const [a, b] = await Promise.all(
    [req.headers.get('Authorization') || '', `Bearer ${env.UPLOAD_SECRET}`].map(s => crypto.subtle.digest('SHA-256', enc.encode(s))),
  );
  return crypto.subtle.timingSafeEqual(a, b);
}
