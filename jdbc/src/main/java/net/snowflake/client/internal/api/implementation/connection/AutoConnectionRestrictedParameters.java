package net.snowflake.client.internal.api.implementation.connection;

import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.TreeSet;
import java.util.function.Function;
import net.snowflake.client.api.exception.ErrorCode;
import net.snowflake.client.internal.api.implementation.exception.SFSQLException;

/**
 * URL parameters of a {@code jdbc:snowflake:auto} URL that are rejected when {@value #ENV_VARIABLE}
 * or the {@value #SYSTEM_PROPERTY} system property is {@code true}. Names match ignoring case and
 * underscores, both as spelled and after {@link AutoConnectionUrl#canonicalKey}. A name with a
 * non-ASCII character is rejected, because the Java-side property lookups fold some non-ASCII
 * characters onto ASCII letters.
 */
public final class AutoConnectionRestrictedParameters {

  public static final String ENV_VARIABLE = "SNOWFLAKE_JDBC_RESTRICT_AUTO_URL_OVERRIDES";
  public static final String SYSTEM_PROPERTY = "net.snowflake.jdbc.restrict_auto_url_overrides";

  private static final Set<String> RESTRICTED =
      Collections.unmodifiableSet(
          new HashSet<>(
              Arrays.asList(
                  "host",
                  "port",
                  "protocol",
                  "ssl",
                  "serverurl",
                  "wifhost",
                  "workloadidentityhost",
                  "oauthauthorizationurl",
                  "oauthtokenrequesturl",
                  "oauthredirecturi",
                  "authenticator",
                  "tokenfilepath",
                  "privatekeyfile",
                  "tlsskipverify",
                  "verifyhostname",
                  "verifycertificates",
                  "customrootstorepath",
                  "extrarootstorepath",
                  "mintlsversion",
                  "maxtlsversion",
                  "crlcheck",
                  "crlcheckmode",
                  "crladvisory",
                  "crlcachedir",
                  "crlallowcertificateswithoutcrlurl",
                  "crlunsafeskipfilepermissionscheck",
                  "disableocspcheck",
                  "disableocspchecks",
                  "insecuremode",
                  "ocspfailopen",
                  "disablesamlurlcheck",
                  "proxy",
                  "proxyhost",
                  "proxyport",
                  "proxyscheme",
                  "proxyprotocol",
                  "proxyuser",
                  "proxypassword",
                  "noproxy",
                  "useproxy",
                  "useproxyenv",
                  "allowemptyproxy",
                  "clientconfigfile",
                  "logpath",
                  "connectiondiaglogpath",
                  "connectiondiagallowlistpath",
                  "unsafefilewrite",
                  "unsafeskipconfigfilepermissionscheck")));

  private AutoConnectionRestrictedParameters() {}

  public static void rejectIfEnabled(
      Map<String, String> urlParameters, Function<String, String> environment) {
    if (!Boolean.parseBoolean(environment.apply(ENV_VARIABLE))
        && !Boolean.getBoolean(SYSTEM_PROPERTY)) {
      return;
    }
    Set<String> rejected = new TreeSet<>();
    for (String name : urlParameters.keySet()) {
      if (!isAscii(name)
          || isRestricted(name)
          || isRestricted(AutoConnectionUrl.canonicalKey(name))) {
        rejected.add(name);
      }
    }
    if (!rejected.isEmpty()) {
      throw new SFSQLException(
          ErrorCode.INVALID_PARAMETER_VALUE,
          "Parameters "
              + rejected
              + " cannot be set in a jdbc:snowflake:auto URL. Set them in the connections.toml"
              + " profile or in the connection properties.");
    }
  }

  private static boolean isAscii(String name) {
    return name.chars().allMatch(c -> c < 128);
  }

  private static boolean isRestricted(String name) {
    return RESTRICTED.contains(name.toLowerCase(Locale.ROOT).replace("_", ""));
  }
}
