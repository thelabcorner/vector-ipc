import sdk = require('@thelabcorner/vectoripc');
async function check():Promise<void> {
  const channel:sdk.Channel=await sdk.connect('types');
  const message:sdk.Message={kind:1,operation:256,correlationId:1n};
  await channel.send(message,new Uint8Array());
  await channel.close();
}
void check;
