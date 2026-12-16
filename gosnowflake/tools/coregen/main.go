// Command coregen turns sf_core libraries into Go core modules for the
// gosnowflake driver and writes them, together with a driver release whose
// go.mod requires every core, as GOPROXY files.
//
// Usage:
//
//	coregen -version v0.1.0-poc -driver-src gosnowflake -out proxy \
//	    -dynamic linux-amd64=libsf_core.so -static linux-amd64=libsf_core.a \
//	    -static-ldflags 'linux-amd64=-lgcc_s -lutil -lrt -lpthread -lm -ldl -lc'
//
// With -version devel, coregen writes only module directories (-dirs) for a
// go.work that uses the driver source tree directly.
package main

import (
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"io/fs"
	"log"
	"os"
	"path/filepath"
	"slices"
	"sort"
	"strings"
	"text/template"
	"time"
	"unicode"

	"golang.org/x/mod/modfile"
	"golang.org/x/mod/module"
	"golang.org/x/mod/semver"
	modzip "golang.org/x/mod/zip"
)

const (
	driverPath  = "go.snowflake.com/drivers/gosnowflake"
	coreabiPath = driverPath + "/internal/coreabi"
	develVer    = "devel"
)

type platformFlag map[string]string

func (p platformFlag) String() string { return fmt.Sprint(map[string]string(p)) }

func (p platformFlag) Set(v string) error {
	name, val, ok := strings.Cut(v, "=")
	if !ok || !validPlatform(name) {
		return fmt.Errorf("want <os>-<arch>=<value>, got %q", v)
	}
	p[name] = val
	return nil
}

func validPlatform(name string) bool {
	goos, goarch, ok := strings.Cut(name, "-")
	return ok && goos != "" && goarch != "" && !strings.Contains(goarch, "-")
}

type config struct {
	version       string
	driverSrc     string
	out           string
	dirs          string
	license       string
	dynamic       platformFlag
	static        platformFlag
	staticLDFlags platformFlag
}

type genModule struct {
	path string
	dir  string
}

func main() {
	cfg := config{dynamic: platformFlag{}, static: platformFlag{}, staticLDFlags: platformFlag{}}
	flag.StringVar(&cfg.version, "version", "", "module version, for example v0.1.0-poc, or devel")
	flag.StringVar(&cfg.driverSrc, "driver-src", "", "driver module source directory")
	flag.StringVar(&cfg.out, "out", "", "GOPROXY directory to write module files into")
	flag.StringVar(&cfg.dirs, "dirs", "", "directory to also write unzipped module directories into")
	flag.StringVar(&cfg.license, "license", "", "LICENSE file to copy into every core module and the driver release")
	flag.Var(cfg.dynamic, "dynamic", "<os>-<arch>=<path to shared library>, repeatable")
	flag.Var(cfg.static, "static", "<os>-<arch>=<path to static library>, repeatable")
	flag.Var(cfg.staticLDFlags, "static-ldflags", "<os>-<arch>=<native link flags for the static library>, repeatable")
	flag.Parse()
	if err := run(cfg); err != nil {
		log.Fatal("coregen: ", err)
	}
}

func run(cfg config) error {
	if err := validate(cfg); err != nil {
		return err
	}
	driverMod, err := readGoMod(filepath.Join(cfg.driverSrc, "go.mod"))
	if err != nil {
		return err
	}
	root := cfg.dirs
	if root == "" {
		if root, err = os.MkdirTemp("", "coregen-"); err != nil {
			return err
		}
		defer os.RemoveAll(root)
	}

	g := &generator{cfg: cfg, root: root, driverMod: driverMod, lockName: lockName(cfg.version)}
	modules, err := g.generate()
	if err != nil {
		return err
	}
	if cfg.out == "" {
		return nil
	}
	for _, m := range modules {
		if err := writeProxyFiles(cfg.out, m, cfg.version); err != nil {
			return fmt.Errorf("%s: %w", m.path, err)
		}
	}
	return nil
}

func validate(cfg config) error {
	switch {
	case cfg.driverSrc == "":
		return errors.New("-driver-src is required")
	case cfg.version == develVer && cfg.out != "":
		return errors.New("-version devel writes only -dirs, not -out")
	case cfg.version != develVer && !semver.IsValid(cfg.version):
		return fmt.Errorf("-version %q is not a semantic version", cfg.version)
	case cfg.out == "" && cfg.dirs == "":
		return errors.New("one of -out or -dirs is required")
	case len(cfg.dynamic) == 0 && len(cfg.static) == 0:
		return errors.New("at least one -dynamic or -static library is required")
	}
	for name, flags := range cfg.staticLDFlags {
		if _, ok := cfg.static[name]; !ok {
			return fmt.Errorf("-static-ldflags %s has no matching -static library", name)
		}
		if i := strings.IndexFunc(flags, func(r rune) bool { return r < ' ' && r != '\t' || r > '~' }); i >= 0 {
			return fmt.Errorf("-static-ldflags %s has a control or non-ASCII character at byte %d: %q", name, i, flags)
		}
	}
	return nil
}

// lockName is the coreabi constant that ties a core release to the driver
// release of the same version.
func lockName(version string) string {
	if version == develVer {
		return "DriverDevel"
	}
	var b strings.Builder
	b.WriteString("Driver")
	for i, r := range version {
		switch {
		case i == 0 && r == 'v':
			b.WriteRune('V')
		case unicode.IsLetter(r) || unicode.IsDigit(r):
			b.WriteRune(r)
		default:
			b.WriteRune('_')
		}
	}
	return b.String()
}

type generator struct {
	cfg       config
	root      string
	driverMod *modfile.File
	lockName  string
}

func (g *generator) generate() ([]genModule, error) {
	var modules []genModule
	for _, name := range sortedKeys(g.cfg.dynamic) {
		m, err := g.dynamicModule(name, g.cfg.dynamic[name])
		if err != nil {
			return nil, fmt.Errorf("dynamic %s: %w", name, err)
		}
		modules = append(modules, m)
	}
	for _, name := range sortedKeys(g.cfg.static) {
		m, err := g.staticModule(name, g.cfg.static[name], g.cfg.staticLDFlags[name])
		if err != nil {
			return nil, fmt.Errorf("static %s: %w", name, err)
		}
		modules = append(modules, m)
	}
	if len(g.cfg.dynamic) > 0 {
		m, err := g.allModule(sortedKeys(g.cfg.dynamic))
		if err != nil {
			return nil, fmt.Errorf("all: %w", err)
		}
		modules = append(modules, m)
	}
	if g.cfg.version == develVer {
		return modules, nil
	}
	driver, err := g.driverRelease(modules)
	if err != nil {
		return nil, fmt.Errorf("driver: %w", err)
	}
	return append(modules, driver), nil
}

func (g *generator) newModule(sub string, requires ...string) (genModule, error) {
	m := genModule{path: driverPath + "/core/" + sub, dir: filepath.Join(g.root, "core", sub)}
	if err := os.RemoveAll(m.dir); err != nil {
		return m, err
	}
	if err := os.MkdirAll(m.dir, 0o755); err != nil {
		return m, err
	}
	f := &modfile.File{}
	if err := f.AddModuleStmt(m.path); err != nil {
		return m, err
	}
	if err := f.AddGoStmt(g.driverMod.Go.Version); err != nil {
		return m, err
	}
	// Devel modules live in a go.work next to the driver source, which supplies
	// the driver and the cores. Go still fetches the go.mod of any required
	// version, so devel modules do not require them.
	if g.cfg.version != develVer {
		for _, p := range append(requires, driverPath) {
			if err := f.AddRequire(p, g.cfg.version); err != nil {
				return m, err
			}
		}
	}
	for _, r := range g.driverMod.Require {
		f.AddNewRequire(r.Mod.Path, r.Mod.Version, true)
	}
	f.Cleanup()
	data, err := f.Format()
	if err != nil {
		return m, err
	}
	if err := os.WriteFile(filepath.Join(m.dir, "go.mod"), data, 0o644); err != nil {
		return m, err
	}
	if g.cfg.license != "" {
		if err := copyFile(g.cfg.license, filepath.Join(m.dir, "LICENSE")); err != nil {
			return m, err
		}
	}
	return m, nil
}

type coreFileData struct {
	Package     string
	Name        string
	CoreabiPath string
	LockName    string
	Embed       string
	SHA256      string
	LDFlags     string
	NoCGOMarker string
}

func (g *generator) fileData(sub, name string) coreFileData {
	return coreFileData{Package: packageName(sub), Name: name, CoreabiPath: coreabiPath, LockName: g.lockName}
}

func (g *generator) dynamicModule(name, libPath string) (genModule, error) {
	m, err := g.newModule(name)
	if err != nil {
		return m, err
	}
	lib, err := os.ReadFile(libPath)
	if err != nil {
		return m, err
	}
	sum := sha256.Sum256(lib)
	embed := "libsf_core" + sharedLibraryExt(name) + ".gz"
	if err := writeGzip(filepath.Join(m.dir, embed), lib); err != nil {
		return m, err
	}
	d := g.fileData(name, name)
	d.Embed = embed
	d.SHA256 = hex.EncodeToString(sum[:])
	if err := writeTemplate(filepath.Join(m.dir, "lock.go"), lockTmpl, d); err != nil {
		return m, err
	}
	return m, writeTemplate(filepath.Join(m.dir, "core_"+goFileSuffix(name)+".go"), dynamicTmpl, d)
}

func (g *generator) staticModule(name, libPath, ldflags string) (genModule, error) {
	sub := name + "-static"
	m, err := g.newModule(sub)
	if err != nil {
		return m, err
	}
	if err := copyFile(libPath, filepath.Join(m.dir, "libsf_core.a")); err != nil {
		return m, err
	}
	d := g.fileData(sub, name)
	d.LDFlags = strings.Join(strings.Fields(ldflags), " ")
	d.NoCGOMarker = "staticCoreRequiresCGOEnabled"
	if err := writeTemplate(filepath.Join(m.dir, "lock.go"), lockTmpl, d); err != nil {
		return m, err
	}
	suffix := goFileSuffix(name)
	if err := writeTemplate(filepath.Join(m.dir, "core_"+suffix+".go"), staticTmpl, d); err != nil {
		return m, err
	}
	return m, writeTemplate(filepath.Join(m.dir, "nocgo_"+suffix+".go"), noCGOTmpl, d)
}

func (g *generator) allModule(names []string) (genModule, error) {
	var requires []string
	for _, name := range names {
		requires = append(requires, driverPath+"/core/"+name)
	}
	m, err := g.newModule("all", requires...)
	if err != nil {
		return m, err
	}
	d := g.fileData("all", "all")
	if err := writeTemplate(filepath.Join(m.dir, "lock.go"), lockTmpl, d); err != nil {
		return m, err
	}
	for _, name := range names {
		d.Name = name
		if err := writeTemplate(filepath.Join(m.dir, "all_"+goFileSuffix(name)+".go"), allTmpl, struct {
			coreFileData
			Import string
		}{d, driverPath + "/core/" + name}); err != nil {
			return m, err
		}
	}
	return m, nil
}

// driverRelease copies the driver source, renames the lock constant after
// the version, and requires every core module at the same version. The
// requirement cycle is what lets `go get` of one side upgrade the other.
func (g *generator) driverRelease(cores []genModule) (genModule, error) {
	m := genModule{path: driverPath, dir: filepath.Join(g.root, "gosnowflake")}
	if err := os.RemoveAll(m.dir); err != nil {
		return m, err
	}
	if err := copyModuleTree(g.cfg.driverSrc, m.dir); err != nil {
		return m, err
	}
	if g.cfg.license != "" {
		if err := copyFile(g.cfg.license, filepath.Join(m.dir, "LICENSE")); err != nil {
			return m, err
		}
	}
	lockFile := filepath.Join(m.dir, "internal", "coreabi", "lock.go")
	src, err := os.ReadFile(lockFile)
	if err != nil {
		return m, err
	}
	const develDecl = "const DriverDevel = true"
	if !bytes.Contains(src, []byte(develDecl)) {
		return m, fmt.Errorf("%s does not declare %q", lockFile, develDecl)
	}
	src = bytes.Replace(src, []byte(develDecl), []byte("const "+g.lockName+" = true"), 1)
	if err := os.WriteFile(lockFile, src, 0o644); err != nil {
		return m, err
	}

	f, err := readGoMod(filepath.Join(m.dir, "go.mod"))
	if err != nil {
		return m, err
	}
	for _, c := range cores {
		if err := f.AddRequire(c.path, g.cfg.version); err != nil {
			return m, err
		}
	}
	f.Cleanup()
	data, err := f.Format()
	if err != nil {
		return m, err
	}
	return m, os.WriteFile(filepath.Join(m.dir, "go.mod"), data, 0o644)
}

// copyModuleTree copies the files that belong to the module rooted at src,
// skipping nested modules the same way a module zip does.
func copyModuleTree(src, dst string) error {
	return filepath.WalkDir(src, func(p string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		rel, err := filepath.Rel(src, p)
		if err != nil {
			return err
		}
		if d.IsDir() {
			if rel != "." {
				if strings.HasPrefix(d.Name(), ".") {
					return filepath.SkipDir
				}
				if _, err := os.Stat(filepath.Join(p, "go.mod")); err == nil {
					return filepath.SkipDir
				}
			}
			return os.MkdirAll(filepath.Join(dst, rel), 0o755)
		}
		if !d.Type().IsRegular() {
			return nil
		}
		return copyFile(p, filepath.Join(dst, rel))
	})
}

func writeProxyFiles(out string, m genModule, version string) error {
	escaped, err := module.EscapePath(m.path)
	if err != nil {
		return err
	}
	vdir := filepath.Join(out, filepath.FromSlash(escaped), "@v")
	if err := os.MkdirAll(vdir, 0o755); err != nil {
		return err
	}
	if err := copyFile(filepath.Join(m.dir, "go.mod"), filepath.Join(vdir, version+".mod")); err != nil {
		return err
	}
	info, err := json.Marshal(struct {
		Version string
		Time    time.Time
	}{version, time.Now().UTC().Truncate(time.Second)})
	if err != nil {
		return err
	}
	if err := os.WriteFile(filepath.Join(vdir, version+".info"), info, 0o644); err != nil {
		return err
	}
	zf, err := os.Create(filepath.Join(vdir, version+".zip"))
	if err != nil {
		return err
	}
	if err := modzip.CreateFromDir(zf, module.Version{Path: m.path, Version: version}, m.dir); err != nil {
		zf.Close()
		return err
	}
	if err := zf.Close(); err != nil {
		return err
	}
	return appendVersion(filepath.Join(vdir, "list"), version)
}

func appendVersion(listFile, version string) error {
	data, err := os.ReadFile(listFile)
	if err != nil && !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	versions := strings.Fields(string(data))
	if !slices.Contains(versions, version) {
		versions = append(versions, version)
	}
	semver.Sort(versions)
	return os.WriteFile(listFile, []byte(strings.Join(versions, "\n")+"\n"), 0o644)
}

func readGoMod(file string) (*modfile.File, error) {
	data, err := os.ReadFile(file)
	if err != nil {
		return nil, err
	}
	return modfile.Parse(file, data, nil)
}

func packageName(sub string) string {
	var b strings.Builder
	for _, r := range sub {
		if unicode.IsLetter(r) || unicode.IsDigit(r) {
			b.WriteRune(unicode.ToLower(r))
		}
	}
	return b.String()
}

func goFileSuffix(name string) string {
	return strings.Replace(name, "-", "_", 1)
}

func sharedLibraryExt(name string) string {
	switch {
	case strings.HasPrefix(name, "darwin-"):
		return ".dylib"
	case strings.HasPrefix(name, "windows-"):
		return ".dll"
	default:
		return ".so"
	}
}

func sortedKeys(m map[string]string) []string {
	keys := make([]string, 0, len(m))
	for k := range m {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	return keys
}

func writeGzip(file string, data []byte) error {
	var buf bytes.Buffer
	w, err := gzip.NewWriterLevel(&buf, gzip.BestCompression)
	if err != nil {
		return err
	}
	if _, err := w.Write(data); err != nil {
		return err
	}
	if err := w.Close(); err != nil {
		return err
	}
	return os.WriteFile(file, buf.Bytes(), 0o644)
}

func copyFile(src, dst string) error {
	in, err := os.Open(src)
	if err != nil {
		return err
	}
	defer in.Close()
	if err := os.MkdirAll(filepath.Dir(dst), 0o755); err != nil {
		return err
	}
	out, err := os.Create(dst)
	if err != nil {
		return err
	}
	if _, err := io.Copy(out, in); err != nil {
		out.Close()
		return err
	}
	return out.Close()
}

func writeTemplate(file string, t *template.Template, data any) error {
	var buf bytes.Buffer
	if err := t.Execute(&buf, data); err != nil {
		return err
	}
	return os.WriteFile(file, buf.Bytes(), 0o644)
}

var lockTmpl = template.Must(template.New("lock").Parse(`// Code generated by coregen. DO NOT EDIT.

// Package {{.Package}} supplies sf_core to go.snowflake.com/drivers/gosnowflake.
// Import it for its side effect.
package {{.Package}}

import "{{.CoreabiPath}}"

// This fails to compile when the driver is not the release this core was built for.
const _ = coreabi.{{.LockName}}
`))

var dynamicTmpl = template.Must(template.New("dynamic").Parse(`// Code generated by coregen. DO NOT EDIT.

package {{.Package}}

import (
	_ "embed"

	"{{.CoreabiPath}}"
)

//go:embed {{.Embed}}
var library []byte

func init() {
	coreabi.RegisterEmbedded("{{.Name}}", library, "{{.SHA256}}")
}
`))

var staticTmpl = template.Must(template.New("static").Parse(`// Code generated by coregen. DO NOT EDIT.

//go:build cgo

package {{.Package}}

/*
#cgo LDFLAGS: ${SRCDIR}/libsf_core.a {{.LDFlags}}
#include <stdint.h>
int32_t sf_core_get_version(char **version_out);
void sf_core_free_string(char *ptr);
*/
import "C"

import (
	"fmt"

	"{{.CoreabiPath}}"
)

type staticCore struct{}

func (staticCore) Name() string { return "{{.Name}}" }

func (staticCore) Mode() string { return "static" }

func (staticCore) LoadedFrom() string { return "the executable (static link)" }

func (staticCore) Version() (string, error) {
	var out *C.char
	if rc := C.sf_core_get_version(&out); rc != 0 {
		return "", fmt.Errorf("gosnowflake: sf_core_get_version returned %d", rc)
	}
	defer C.sf_core_free_string(out)
	return C.GoString(out), nil
}

func init() {
	coreabi.Register(staticCore{})
}
`))

var noCGOTmpl = template.Must(template.New("nocgo").Parse(`// Code generated by coregen. DO NOT EDIT.

//go:build !cgo

package {{.Package}}

// The static core links libsf_core.a through cgo. Building it with
// CGO_ENABLED=0 stops here with "undefined: {{.NoCGOMarker}}".
var _ = {{.NoCGOMarker}}
`))

var allTmpl = template.Must(template.New("all").Parse(`// Code generated by coregen. DO NOT EDIT.

package {{.Package}}

import _ "{{.Import}}"
`))
