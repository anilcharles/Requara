// Stand-ins for the hero take (site/hero/README.md), started by server.sh on :28090.
//  - /v1: an OpenAI-compatible provider for Ask Requara with one written answer, so that a take
//    needs no key and is the same every time. The panel, the reads, the preview and Apply are the app's own.
//  - /v2/shipments/{id}: a carrier's API that wants a Bearer token, for the 401 the chat explains.
import http from 'node:http';

const ANSWER = 'The server got no token. Auth on **Retrieve a shipment** is set to None, so it skips the Bearer token that the Shipments API sends.\n\n'
  + 'Staging has that token, `secret_key`. Setting auth to Inherit should fix this.';
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const json = (res, status, v) => { res.writeHead(status, { 'Content-Type': 'application/json' }); res.end(JSON.stringify(v)); };

async function chat(res, body) {
  const { messages } = JSON.parse(body);
  const asked = messages.findLast((m) => m.role === 'user').content;
  const id = asked.match(/The open request: .*?"id":"([0-9a-f-]{36})"/)?.[1];
  const env = asked.match(/active environment's id: ([0-9a-f-]{36})/)?.[1];
  const turn = messages.slice(messages.findLastIndex((m) => m.role === 'user')).filter((m) => m.role === 'assistant').length;
  res.writeHead(200, { 'Content-Type': 'text/event-stream' });
  const send = (delta, finish_reason = null) => res.write(`data: ${JSON.stringify({ choices: [{ index: 0, delta, finish_reason }] })}\n\n`);
  const call = (name, args) => { send({ tool_calls: [{ index: 0, id: `call_${turn}`, function: { name, arguments: JSON.stringify(args) } }] }); send({}, 'tool_calls'); };
  await sleep(500);
  if (turn === 0) call('get_environment', { id: env });
  else if (turn === 1) {
    for (const word of ANSWER.split(/(?<= )/)) { send({ content: word }); await sleep(70); }
    call('update_request', { id, changes: { auth: { type: 'inherit' } } });
  } else send({}, 'stop');
  res.end('data: [DONE]\n\n');
}

http.createServer(async (req, res) => {
  let body = '';
  for await (const c of req) body += c;
  const shipment = req.url.match(/^\/v2\/shipments\/([\w-]+)$/)?.[1];
  if (req.url === '/v1/models') json(res, 200, { data: [{ id: 'fieldline-assistant', name: 'Fieldline assistant' }] });
  else if (req.url === '/v1/chat/completions') await chat(res, body);
  else if (!shipment) json(res, 404, { error: 'not_found' });
  else if (!/^Bearer \S/.test(req.headers.authorization ?? '')) json(res, 401, { error: 'missing_token', message: 'Authorization header is required' });
  else json(res, 200, { id: shipment, object: 'shipment', service: 'express', weight_grams: 4200, origin: 'loc_Stg01', destination_postcode: '3011 AB', status: 'in_transit', tracking_number: 'FL482093311NL' });
}).listen(28090, '127.0.0.1');
