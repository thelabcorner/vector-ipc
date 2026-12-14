import {connect,type Channel,type Message} from '@thelabcorner/vectoripc';
import {Library,packagedLibraryPath} from '@thelabcorner/vectoripc/bun';
async function check():Promise<void> {
  const channel:Channel=await connect('types');
  const message:Message={kind:1,operation:256,correlationId:1n};
  await channel.send(message,new Uint8Array());
  const result=await channel.receive(8);
  const id:bigint=result.message.correlationId;
  void id; await channel.close();
}
function ffi():void {
  using lib=new Library(packagedLibraryPath());
  using channel=lib.connect('types');
  channel.receiveInto(new Uint8Array(8));
}
void check; void ffi;
