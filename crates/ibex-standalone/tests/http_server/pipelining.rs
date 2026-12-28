use super::check_http_client;

// A destroyed reply that waits for the socket stops the output, not the requests behind it.
#[test]
fn requests_behind_an_aborted_reply_are_still_handled() {
    check_http_client(
        "abort-table.cjs",
        r#"const http = require('node:http'), net = require('node:net');
setTimeout(() => { throw Error('timeout'); },20000).unref();
const get = p => `GET /${p} HTTP/1.1\r\nHost: localhost\r\n\r\n`;
const post = p => `POST /${p} HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\nhi`;
const run = (last, ...parts) => new Promise(resolve => {
  const seen = [], ended = [];
  let bytes = '', checked = false;
  const check = () => {
    if (checked || seen.at(-1) !== last || !bytes.includes('done') && last !== '/x') return;
    // The end of the body can arrive on its own.
    checked = true;
    // Leave time for a request that must not arrive.
    setTimeout(() => {
      console.log(seen.join(' '),'|',ended.sort().join(' '),'|',bytes.split('HTTP/1.1 200').length-1);
      client.destroy();
      server.close(resolve);
    },50);
  };
  const server = http.createServer((req,res) => {
    seen.push(req.url);
    res.on('finish',() => ended.push(req.url));
    req.on('error',() => {}).resume();
    if (req.url === '/x') res.destroy();
    else if (req.url === '/1') { res.write('wait'); setImmediate(() => res.end('done')); }
    else res.end('ok');
    check();
  });
  let client;
  server.listen(0,'127.0.0.1',async () => {
    client = net.connect(server.address().port,'127.0.0.1');
    client.on('error',() => {}).on('data',data => { bytes += data; check(); });
    for (const part of parts) {
      client.write(part);
      await new Promise(done => setTimeout(done,30));
    }
  });
});
(async () => {
  await run('/2',get('1')+get('x'),get('2'));
  await run('/3',get('1')+get('x')+get('2')+get('3'));
  await run('/3',get('1')+get('x')+post('2')+get('3'));
  await run('/4',get('1')+get('x')+get('2')+post('3')+get('4'));
  await run('/x',get('x')+get('2')+get('3'));
})();"#,
        "/1 /x /2 | /1 | 1\n/1 /x /2 /3 | /1 | 1\n/1 /x /2 /3 | /1 | 1\n/1 /x /2 /3 /4 | /1 | 1\n/x |  | 0\n",
    );
}

// @ref LLP 0019.003#5-http-server — an upload ends read-ahead for the connection. The last request
// behind it still gets its reply when the client has already finished writing.
#[test]
fn peer_eof_after_an_upload_keeps_the_last_request() {
    check_http_client(
        "upload-peer-end.cjs",
        r#"const http = require('node:http'), net = require('node:net');
setTimeout(() => { throw Error('timeout'); },20000).unref();
const head = (method,rest='') => `${method} / HTTP/1.1\r\nHost: localhost\r\n${rest}\r\n`;
const kinds = {G:head('GET'),P:head('POST','Content-Length: 2\r\n')+'hi',
  C:head('POST','Transfer-Encoding: chunked\r\n')+'2\r\nhi\r\n0\r\n\r\n',X:'GET / HTTP/1.1\r\nHo'};
const server = http.createServer((req,res) => { req.on('error',() => {}).resume(); res.end('ok'); });
const run = (name,wait) => new Promise(resolve => {
  const client = net.connect(server.address().port,'127.0.0.1');
  let text = '';
  client.on('error',() => {}).on('data',data => text += data)
    .on('close',() => resolve(name+' '+(text.split('HTTP/1.1 200').length-1)));
  const parts = [...name].map(kind => kinds[kind]);
  if (!wait) return client.end(parts.join(''));
  client.write(parts[0]);
  setTimeout(() => client.end(parts.slice(1).join('')),30);
});
server.listen(0,'127.0.0.1',async () => {
  const out = [];
  for (const name of ['PG','PGG','GPG','PP','GGG','PGPG','CG','PPCG','PX']) out.push(await run(name));
  out.push(await run('PG',true),await run('CG',true));
  console.log(out.join(', '));
  server.close();
});"#,
        "PG 2, PGG 3, GPG 3, PP 2, GGG 3, PGPG 4, CG 2, PPCG 4, PX 1, PG 2, CG 2\n",
    );
}
