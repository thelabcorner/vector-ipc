const assert=require('node:assert/strict');
const sdk=require('@thelabcorner/vectoripc');
(async()=>{
  const server=await sdk.listen('dist-cjs-'+process.pid);
  let client,peer;
  try {
    client=await sdk.connect('dist-cjs-'+process.pid);
    peer=await server.accept();
    await client.send({kind:1,operation:256,correlationId:1n},Buffer.from([0,255]));
    assert.deepEqual([...(await peer.receive(8)).payload],[0,255]);
    console.log('PASS installed CommonJS addon');
  } finally {await Promise.all([server.close(),client?.close(),peer?.close()]);}
})().catch(e=>{console.error(e);process.exitCode=1;});
