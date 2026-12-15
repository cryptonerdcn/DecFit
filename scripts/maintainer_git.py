"""Command-level Git controls for read-only maintainer source inspection."""
import os


CONFIG = (("core.fsmonitor", "false"), ("core.hooksPath", os.devnull),
          ("credential.helper", ""), ("init.templateDir", ""),
          ("core.pager", "cat"), ("log.showSignature", "false"))


def environment(base=None):
    # Command-scope configuration also reaches Git started inside the scanner.
    # A remote clone does not carry local config, but --root can select one.
    result = {key: value for key, value in (os.environ if base is None else base).items()
              if not key.startswith("GIT_") and key != "GCM_INTERACTIVE"}
    result.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_SYSTEM=os.devnull,
                  GIT_CONFIG_GLOBAL=os.devnull, GIT_ATTR_NOSYSTEM="1",
                  GIT_NO_REPLACE_OBJECTS="1", GIT_NO_LAZY_FETCH="1",
                  GIT_OPTIONAL_LOCKS="0", GIT_TERMINAL_PROMPT="0",
                  GIT_PAGER="cat", GCM_INTERACTIVE="Never", GIT_CONFIG_COUNT=str(len(CONFIG)))
    for index, (key, value) in enumerate(CONFIG):
        result["GIT_CONFIG_KEY_" + str(index)] = key
        result["GIT_CONFIG_VALUE_" + str(index)] = value
    return result


def command(root, arguments):
    result = ["git", "--no-replace-objects"]
    for key, value in CONFIG:
        result += ["-c", key + "=" + value]
    return [*result, "-C", str(root), *arguments]
