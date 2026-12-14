const {app}=require('electron');
const assert=require('node:assert/strict');
const sdk=require('@thelabcorner/vectoripc');
app.whenReady().then(async()=>{
  const endpoint='dist-electron-'+process.pid;
  const server=await sdk.listen(endpoint);
  let client,peer;
  try {
    client=await sdk.connect(endpoint); peer=await server.accept();
    await client.send({kind:1,operation:256,correlationId:1n},Buffer.from([0,255]));
    assert.deepEqual([...(await peer.receive(8)).payload],[0,255]);
    console.log('PASS installed Electron main-process addon',process.versions.electron);
  } finally {await Promise.all([server.close(),client?.close(),peer?.close()]);}
}).then(()=>app.exit(0),e=>{console.error(e);app.exit(1);});
