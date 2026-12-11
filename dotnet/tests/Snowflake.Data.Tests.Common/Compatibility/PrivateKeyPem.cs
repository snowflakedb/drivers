#if !NETFRAMEWORK
using System.Security.Cryptography;
#endif

namespace Snowflake.Data.Tests.Compatibility;

public static class PrivateKeyPem
{
#if NETFRAMEWORK
    public static bool IsSupported => false;

    public static string DecryptRsaToPkcs8(string encryptedPem, string password) =>
        throw new PlatformNotSupportedException("Converting PKCS#8 PEM keys needs .NET 5 or later.");

    public static string EncryptRsaToPkcs8(string pem, string password) =>
        throw new PlatformNotSupportedException("Converting PKCS#8 PEM keys needs .NET 5 or later.");
#else
    public static bool IsSupported => true;

    public static string DecryptRsaToPkcs8(string encryptedPem, string password)
    {
        using var rsa = RSA.Create();
        rsa.ImportFromEncryptedPem(encryptedPem, password);
        return new string(PemEncoding.Write("PRIVATE KEY", rsa.ExportPkcs8PrivateKey()));
    }

    public static string EncryptRsaToPkcs8(string pem, string password)
    {
        using var rsa = RSA.Create();
        rsa.ImportFromPem(pem);
        var encrypted = rsa.ExportEncryptedPkcs8PrivateKey(
            password,
            new PbeParameters(PbeEncryptionAlgorithm.Aes256Cbc, HashAlgorithmName.SHA256, 100_000));
        return new string(PemEncoding.Write("ENCRYPTED PRIVATE KEY", encrypted));
    }
#endif
}
