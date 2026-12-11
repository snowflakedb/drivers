using System.Net.Http;
using System.Net.Http.Headers;
using System.Text;
using System.Text.Json;

namespace Snowflake.Data.Tests.E2E.AuthBrowser;

internal static class OauthAccessToken
{
    internal static async Task<string> RetrieveAsync(
        string tokenUrl,
        string clientId,
        string clientSecret,
        string user,
        string password,
        string role,
        CancellationToken cancellationToken)
    {
        using var http = new HttpClient();
        using var request = new HttpRequestMessage(HttpMethod.Post, tokenUrl)
        {
            Content = new FormUrlEncodedContent(new Dictionary<string, string>
            {
                ["username"] = user,
                ["password"] = password,
                ["grant_type"] = "password",
                ["scope"] = $"session:role:{role.ToLowerInvariant()}",
            }),
        };
        request.Headers.Authorization = new AuthenticationHeaderValue(
            "Basic", Convert.ToBase64String(Encoding.UTF8.GetBytes($"{clientId}:{clientSecret}")));

        using var response = await http.SendAsync(request, cancellationToken).ConfigureAwait(false);
        var body = await response.Content.ReadAsStringAsync().ConfigureAwait(false);
        if (!response.IsSuccessStatusCode)
            throw new InvalidOperationException($"OAuth token request failed with HTTP {(int)response.StatusCode}");

        using var document = JsonDocument.Parse(body);
        if (!document.RootElement.TryGetProperty("access_token", out var accessToken))
            throw new InvalidOperationException("OAuth token response has no access_token");
        return accessToken.GetString()!;
    }
}
