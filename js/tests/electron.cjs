const {app} = require('electron');
const assert = require('node:assert/strict');
const {listen,connect} = require('../index.cjs');
app.whenReady().then(async()=>{
  const name='electron-'+process.pid;
  if(process.platform!=='win32') {
    await assert.rejects(listen(name), e=>e.status===4);
    console.log('PASS Electron unsupported-platform contract');
    return;
  }
  const server=await listen(name);
  let client,peer;
  try {
    const accept=server.accept(2000);
    client=await connect(name);
    peer=await accept;
    const waiting=peer.waitReadable(100);
    let tick=false; await new Promise(r=>setTimeout(()=>{tick=true;r();},5));
    assert.equal(tick,true); assert.equal(await waiting,false);
    await client.send({kind:1,operation:256,correlationId:0xffffffffffffffffn},Buffer.from([1,0,255]));
    const received=await peer.receive(8);
    assert.deepEqual([...received.payload],[1,0,255]);
    console.log('PASS Electron main-process Node-API, event loop and native exchange',process.versions.electron);
  } finally {await Promise.all([peer?.close(),client?.close(),server.close()]);}
}).then(()=>app.exit(0),e=>{console.error(e);app.exit(1);});
