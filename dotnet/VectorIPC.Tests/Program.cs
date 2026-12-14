using VectorIPC;

static void Check(bool value, string name)
{
    if (!value) throw new Exception(name);
}

static void Status(uint status, Action action, uint required = 0)
{
    try { action(); throw new Exception("Expected transport exception"); }
    catch (TransportException error) { Check(error.Status == status && error.Required == required, "Unexpected native error"); }
}

Library.Load(Environment.GetEnvironmentVariable("VECTORIPC_LIBRARY") ?? throw new Exception("VECTORIPC_LIBRARY is required"));
if (args.Length == 2 && args[0] == "echo")
{
    using var server = Library.Listen(args[1]);
    Console.WriteLine("READY");
    using var channel = server.Accept(10000);
    byte[] buffer = new byte[64];
    var (message, count) = channel.ReceiveInto(buffer);
    channel.Send(new Message(2, message.Operation, message.CorrelationId), buffer.AsSpan(0, count));
    return;
}
foreach (string endpoint in new[] { "", "a/b", "a\0b", "é", new string('a', 81) })
{
    try { using var bad = Library.Listen(endpoint); throw new Exception("Invalid endpoint accepted"); }
    catch (ArgumentException) { }
}
if (!OperatingSystem.IsWindows())
{
    Status(4, () => Library.Listen("unsupported"));
    Console.WriteLine("PASS POSIX unsupported and validation");
    return;
}
string name = "dotnet-" + Guid.NewGuid().ToString("N");
using var listener = Library.Listen(name);
using var client = Library.Connect(name);
using var peer = listener.Accept();
Check(!peer.WaitReadable(0), "idle poll");
Check(peer.IsOpen && peer.PeerPid != 0, "peer metadata");
client.Send(new Message(1, 256, 7), new byte[] { 1, 0, 2 });
Check(peer.WaitReadable(), "readiness");
byte[] bytes = new byte[32];
var (header, length) = peer.ReceiveInto(bytes);
Check(header == new Message(1, 256, 7) && bytes.AsSpan(0, length).SequenceEqual(new byte[] { 1, 0, 2 }), "roundtrip");
peer.Send(new Message(2, 256, 7), new byte[] { 1, 2, 3, 4 });
Status(19, () => client.ReceiveInto(new byte[1]), 4);
Check(client.IsOpen, "drain preserves connection");
peer.Send(new Message(2, 256, 8), ReadOnlySpan<byte>.Empty);
Check(client.ReceiveInto(Span<byte>.Empty) == (new Message(2, 256, 8), 0), "empty frame");
Status(7, () => client.ReceiveInto(bytes, 10));
Check(!client.IsOpen, "framed timeout poison");
client.Dispose();
try { _ = client.IsOpen; throw new Exception("use after dispose accepted"); }
catch (ObjectDisposedException) { }
Console.WriteLine("PASS .NET validation, ABI, native roundtrip, drain, deadline and disposal");
