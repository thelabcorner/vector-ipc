using System.Reflection;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

namespace VectorIPC;

public readonly record struct Message(uint Kind, uint Operation, ulong CorrelationId, uint Flags = 0);

public sealed class TransportException(uint status, uint phase, uint platformCode, uint required = 0)
    : Exception($"VectorIPC status={status} phase={phase} platform={platformCode}")
{
    public uint Status { get; } = status;
    public uint Phase { get; } = phase;
    public uint PlatformCode { get; } = platformCode;
    public uint Required { get; } = required;
}

[StructLayout(LayoutKind.Sequential)]
internal struct NativeError
{
    internal uint Status, Phase, PlatformCode;
}

[StructLayout(LayoutKind.Sequential)]
internal struct NativeMessage
{
    internal uint Kind, Flags, Operation, PayloadSize;
    internal ulong CorrelationId;
}

internal sealed class ServerHandle : SafeHandleZeroOrMinusOneIsInvalid
{
    public ServerHandle() : base(true) { }
    protected override bool ReleaseHandle() { Native.vipc_server_destroy(handle); return true; }
}

internal sealed class ChannelHandle : SafeHandleZeroOrMinusOneIsInvalid
{
    public ChannelHandle() : base(true) { }
    protected override bool ReleaseHandle() { Native.vipc_channel_destroy(handle); return true; }
}

internal static unsafe class Native
{
    internal const string Name = "vectoripc_abi1";
    [DllImport(Name, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern uint vipc_abi_version();
    [DllImport(Name, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern uint vipc_server_create([MarshalAs(UnmanagedType.LPUTF8Str)] string endpoint, out ServerHandle server, out NativeError error);
    [DllImport(Name, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern void vipc_server_destroy(nint server);
    [DllImport(Name, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern uint vipc_server_accept(ServerHandle server, uint timeout, out ChannelHandle channel, out NativeError error);
    [DllImport(Name, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern uint vipc_client_connect([MarshalAs(UnmanagedType.LPUTF8Str)] string endpoint, uint timeout, out ChannelHandle channel, out NativeError error);
    [DllImport(Name, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern void vipc_channel_destroy(nint channel);
    [DllImport(Name, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern int vipc_channel_is_open(ChannelHandle channel);
    [DllImport(Name, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern uint vipc_channel_peer_pid(ChannelHandle channel);
    [DllImport(Name, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern uint vipc_channel_peer_session_id(ChannelHandle channel);
    [DllImport(Name, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern uint vipc_channel_wait_readable(ChannelHandle channel, uint timeout, out NativeError error);
    [DllImport(Name, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern uint vipc_channel_send(ChannelHandle channel, in NativeMessage message, byte* payload, uint timeout, out NativeError error);
    [DllImport(Name, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern uint vipc_channel_receive(ChannelHandle channel, out NativeMessage message, byte* payload, uint capacity, out uint size, uint timeout, out NativeError error);
    [DllImport(Name, CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    internal static extern uint vipc_protocol_validate(in NativeMessage message);

    internal static void Check(uint status, NativeError error, uint required = 0)
    {
        if (status != 0) throw new TransportException(status, error.Phase, error.PlatformCode, required);
    }
    internal static uint Timeout(uint milliseconds)
    {
        if (milliseconds > 86400000) throw new ArgumentOutOfRangeException(nameof(milliseconds));
        return milliseconds;
    }
    internal static void Endpoint(string endpoint)
    {
        ArgumentNullException.ThrowIfNull(endpoint);
        if (endpoint.Length is < 1 or > 80 || endpoint.Any(c => !char.IsAsciiLetterOrDigit(c) && c is not ('.' or '_' or '-')))
            throw new ArgumentException("Invalid endpoint", nameof(endpoint));
    }
}

/// <summary>Explicitly selects the ABI library once per process; no ambient DLL search.</summary>
public static class Library
{
    private static readonly object Gate = new();
    private static string? loadedPath;
    private static nint module;
    private static bool ready;

    public static void Load(string path)
    {
        ArgumentException.ThrowIfNullOrEmpty(path);
        string full = Path.GetFullPath(path);
        lock (Gate)
        {
            if (loadedPath is not null)
            {
                if (!ready || !string.Equals(loadedPath, full, OperatingSystem.IsWindows() ? StringComparison.OrdinalIgnoreCase : StringComparison.Ordinal))
                    throw new InvalidOperationException("A different or incompatible VectorIPC library is already bound.");
                return;
            }
            if (Marshal.SizeOf<NativeMessage>() != 24 || Marshal.OffsetOf<NativeMessage>(nameof(NativeMessage.CorrelationId)).ToInt32() != 16 || Marshal.SizeOf<NativeError>() != 12)
                throw new PlatformNotSupportedException("VectorIPC ABI layout mismatch");
            nint candidate = NativeLibrary.Load(full);
            try
            {
                var abi = Marshal.GetDelegateForFunctionPointer<AbiVersion>(NativeLibrary.GetExport(candidate, "vipc_abi_version"));
                if (abi() != 1) throw new PlatformNotSupportedException("VectorIPC ABI version mismatch");
                NativeLibrary.SetDllImportResolver(typeof(Native).Assembly, Resolve);
            }
            catch
            {
                NativeLibrary.Free(candidate);
                throw;
            }
            module = candidate;
            loadedPath = full;
            ready = true; // Lifetime of process: handles may outlive their callers.
        }
    }
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    private delegate uint AbiVersion();
    private static nint Resolve(string name, Assembly assembly, DllImportSearchPath? path)
        => name == Native.Name ? module : 0;
    private static void EnsureLoaded()
    {
        lock (Gate) if (!ready) throw new InvalidOperationException("Call Library.Load with an explicit native library path first.");
    }

    public static Server Listen(string endpoint)
    {
        EnsureLoaded();
        Native.Endpoint(endpoint);
        uint status = Native.vipc_server_create(endpoint, out var handle, out var error);
        if (status != 0) { handle.Dispose(); Native.Check(status, error); }
        return new Server(handle);
    }
    public static Channel Connect(string endpoint, uint timeoutMs = 5000)
    {
        EnsureLoaded();
        Native.Endpoint(endpoint);
        uint status = Native.vipc_client_connect(endpoint, Native.Timeout(timeoutMs), out var handle, out var error);
        if (status != 0) { handle.Dispose(); Native.Check(status, error); }
        return new Channel(handle);
    }
}

public sealed class Server : IDisposable
{
    private readonly ServerHandle handle;
    internal Server(ServerHandle handle) => this.handle = !handle.IsInvalid ? handle : throw new InvalidOperationException("Null native server");
    public Channel Accept(uint timeoutMs = 5000)
    {
        uint status = Native.vipc_server_accept(handle, Native.Timeout(timeoutMs), out var result, out var error);
        if (status != 0) { result.Dispose(); Native.Check(status, error); }
        return new Channel(result);
    }
    public void Dispose() => handle.Dispose();
}

public sealed unsafe class Channel : IDisposable
{
    public const int MaxPayload = 16 * 1024 * 1024;
    private readonly ChannelHandle handle;
    internal Channel(ChannelHandle handle) => this.handle = !handle.IsInvalid ? handle : throw new InvalidOperationException("Null native channel");
    public bool IsOpen => Native.vipc_channel_is_open(handle) != 0;
    public uint PeerPid => Native.vipc_channel_peer_pid(handle);
    public uint PeerSessionId => Native.vipc_channel_peer_session_id(handle);
    public bool WaitReadable(uint timeoutMs = 5000)
    {
        uint status = Native.vipc_channel_wait_readable(handle, Native.Timeout(timeoutMs), out var error);
        if (status == 7) return false;
        Native.Check(status, error);
        return true;
    }
    public void Send(Message message, ReadOnlySpan<byte> payload, uint timeoutMs = 5000)
    {
        if (payload.Length > MaxPayload) throw new ArgumentOutOfRangeException(nameof(payload));
        NativeMessage native = new() { Kind = message.Kind, Operation = message.Operation, CorrelationId = message.CorrelationId, Flags = message.Flags, PayloadSize = (uint)payload.Length };
        if (Native.vipc_protocol_validate(in native) != 0) throw new ArgumentException("Invalid message", nameof(message));
        fixed (byte* ptr = payload)
            Native.Check(Native.vipc_channel_send(handle, in native, ptr, Native.Timeout(timeoutMs), out var error), error);
    }
    public (Message Message, int Count) ReceiveInto(Span<byte> buffer, uint timeoutMs = 5000)
    {
        if (buffer.Length > MaxPayload) throw new ArgumentOutOfRangeException(nameof(buffer));
        fixed (byte* ptr = buffer)
        {
            uint status = Native.vipc_channel_receive(handle, out var native, ptr, (uint)buffer.Length, out uint count, Native.Timeout(timeoutMs), out var error);
            Native.Check(status, error, status == 19 ? native.PayloadSize : 0);
            return (new Message(native.Kind, native.Operation, native.CorrelationId, native.Flags), (int)count);
        }
    }
    public void Dispose() => handle.Dispose();
}
