namespace Snowflake.Data.Tests.Wiremock;

/// <summary>
/// Assembly fixture that limits how many WireMock JVMs start at once in this assembly.
/// </summary>
/// <remarks>
/// Each test starts its own JVM, and the parallel test run starts dozens at once. JVMs that load
/// the mappings tree together share the CPU, so each one takes as long as the whole batch and can
/// exceed the startup timeouts on a small runner. At most one start per core runs at a time, so
/// the timeouts measure a single start.
/// </remarks>
public sealed class WiremockStartupFixture : IDisposable
{
    private readonly SemaphoreSlim _startSlots = new(Environment.ProcessorCount);

    /// <summary>
    /// Starts <paramref name="wiremock"/> in a startup slot. <paramref name="afterStart"/> runs before the slot
    /// is released, so admin calls on the fresh instance are limited the same way as the startup itself.
    /// </summary>
    public async Task StartAsync(WiremockClient wiremock,
        Func<WiremockClient, CancellationToken, Task>? afterStart = null,
        CancellationToken cancellationToken = default)
    {
        await _startSlots.WaitAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            await wiremock.StartAsync(cancellationToken: cancellationToken).ConfigureAwait(false);
            if (afterStart is not null)
                await afterStart(wiremock, cancellationToken).ConfigureAwait(false);
        }
        finally
        {
            _startSlots.Release();
        }
    }

    public void Dispose() => _startSlots.Dispose();
}
