using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace TwoLibrary;

/// <summary>P/Invoke wrapper over twolibrary.h (ABI version 1). Calls block;
/// always call from a background task.</summary>
public static class Bridge
{
    private const string Lib = "twolibrary_bridge";

    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
    private static extern uint tl_abi_version();

    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr tl_call(byte[] requestUtf8);

    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
    private static extern void tl_free(IntPtr s);

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    public delegate void StatusCallback(IntPtr json, IntPtr context);

    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr tl_agent_start(byte[] requestUtf8, StatusCallback cb, IntPtr context);

    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
    private static extern void tl_agent_stop(IntPtr handle);

    public static uint AbiVersion => tl_abi_version();

    public sealed class BridgeException(string message) : Exception(message);

    private static byte[] Z(string s) => System.Text.Encoding.UTF8.GetBytes(s + "\0");

    public static JsonNode? Call(string cmd, JsonObject? args = null)
    {
        var req = new JsonObject { ["cmd"] = cmd, ["args"] = args ?? new JsonObject(), ["keys"] = Secrets.KeysObject() };
        var ptr = tl_call(Z(req.ToJsonString()));
        if (ptr == IntPtr.Zero) throw new BridgeException("bridge returned nothing");
        try
        {
            var text = Marshal.PtrToStringUTF8(ptr) ?? "{}";
            var obj = JsonNode.Parse(text)!.AsObject();
            if (obj["ok"]?.GetValue<bool>() == true) return obj["result"];
            throw new BridgeException(obj["error"]?.GetValue<string>() ?? "unknown error");
        }
        finally { tl_free(ptr); }
    }

    public static Task<JsonNode?> CallAsync(string cmd, JsonObject? args = null) => Task.Run(() => Call(cmd, args));

    public static Task<T?> CallAsync<T>(string cmd, JsonObject? args = null) => Task.Run(() => Call(cmd, args).As<T>());

    private static StatusCallback? _keepAlive;
    private static Action<JsonNode>? _onStatus;
    private static IntPtr _agent;

    public static void StartAgent(Action<JsonNode> onStatus)
    {
        StopAgent();
        _onStatus = onStatus;
        _keepAlive = (json, _) =>
        {
            var s = Marshal.PtrToStringUTF8(json);
            if (s != null && JsonNode.Parse(s) is JsonNode n) onStatus(n);
        };
        _agent = tl_agent_start(Z("{\"cmd\":\"agent\",\"args\":{\"poll_secs\":1},\"keys\":" + Secrets.KeysObject().ToJsonString() + "}"), _keepAlive, IntPtr.Zero);
    }

    public static void StopAgent()
    {
        if (_agent != IntPtr.Zero) { tl_agent_stop(_agent); _agent = IntPtr.Zero; }
    }

    public static Task RestartAgentAsync() => Task.Run(() =>
    {
        var cb = _onStatus;
        StopAgent();
        if (cb != null) StartAgent(cb);
    });
}

/// <summary>SQLCipher passphrases, protected with DPAPI for the current user.
/// TwoLibrary does not ship vendor passphrases.</summary>
public static class Secrets
{
    private static string Dir => Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "TwoLibrary", "keys");

    public static void Set(string name, string value)
    {
        Directory.CreateDirectory(Dir);
        var data = System.Security.Cryptography.ProtectedData.Protect(System.Text.Encoding.UTF8.GetBytes(value), null, System.Security.Cryptography.DataProtectionScope.CurrentUser);
        File.WriteAllBytes(Path.Combine(Dir, name + ".dpapi"), data);
    }

    public static string? Get(string name)
    {
        var p = Path.Combine(Dir, name + ".dpapi");
        if (!File.Exists(p)) return null;
        try
        {
            var data = System.Security.Cryptography.ProtectedData.Unprotect(File.ReadAllBytes(p), null, System.Security.Cryptography.DataProtectionScope.CurrentUser);
            return System.Text.Encoding.UTF8.GetString(data);
        }
        catch { return null; }
    }

    public static void Forget()
    {
        foreach (var n in new[] { "rekordbox", "onelibrary" })
        {
            var p = Path.Combine(Dir, n + ".dpapi");
            if (File.Exists(p)) File.Delete(p);
        }
    }

    public static JsonObject KeysObject()
    {
        var o = new JsonObject();
        if (Get("rekordbox") is string r) o["rekordbox"] = r;
        if (Get("onelibrary") is string u) o["onelibrary"] = u;
        return o;
    }
}
