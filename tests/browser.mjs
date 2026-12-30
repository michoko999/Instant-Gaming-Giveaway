// Navigateur des tests : Google Chrome installé sur la machine (c'est le cas sur GitHub), ou celui
// indiqué par CHROMIUM_PATH.
import { createServer } from 'node:http';
import { chromium } from 'playwright-core';

/** Serveur local ; `answer(url)` donne la réponse : { status, headers, body }. */
export async function serve(answer) {
  const server = createServer((request, response) => {
    const { status = 200, headers = {}, body = '' } = answer(new URL(request.url, `http://${request.headers.host}`), request);
    response.writeHead(status, headers).end(body);
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  return server;
}

/** Navigateur coupé d'Internet : toutes les adresses mènent au serveur local. */
export function launch(server) {
  const args = ['--no-proxy-server', `--host-resolver-rules=MAP * 127.0.0.1:${server.address().port}`];
  const executablePath = process.env.CHROMIUM_PATH;
  return chromium.launch({ args, ...(executablePath ? { executablePath } : { channel: 'chrome' }) });
}
