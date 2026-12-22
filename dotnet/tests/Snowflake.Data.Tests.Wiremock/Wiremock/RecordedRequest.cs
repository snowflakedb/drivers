namespace Snowflake.Data.Tests.Wiremock;

public sealed class RecordedRequest
{
    public RecordedRequest(string method, string url, string body, IReadOnlyDictionary<string, string> headers)
    {
        Method = method;
        Url = url;
        Body = body;
        Headers = headers;
    }

    public string Method { get; }

    public string Url { get; }

    public string Body { get; }

    public IReadOnlyDictionary<string, string> Headers { get; }

    public string? Authorization => Headers.TryGetValue("Authorization", out var result) ? result : null;
}
