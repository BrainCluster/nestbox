// Translating ahead (spec section 9.4). Zygote's children record which
// blocks their threads translate in their first seconds, as (file, offset)
// so that the record survives a reboot, into the container's `a32-ahead/`
// (one file per app, merged with what earlier starts recorded). Zygote
// translates the main threads' blocks while it waits for its next fork:
// every app's main thread then starts with them, as a fork keeps the
// forking thread's code cache.
#include "a32.h"

#include <dirent.h>
#include <fcntl.h>
#include <signal.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <unistd.h>
#include <malloc.h>

#include <algorithm>
#include <new>
#include <tuple>
#include <unordered_map>

namespace a32 {

bool is_zygote = false;
std::atomic<bool> ahead_recording{false};
thread_local bool ahead_translating = false;
size_t ahead_blocks = 0;

namespace {

constexpr int64_t RECORD_NS = 10'000'000'000;  // what a cold start translates
constexpr uint32_t REC_MAX = 1u << 16;          // blocks recorded per thread
constexpr size_t FILE_MAX = 400'000;            // entries kept per app
// A child records what it had to translate itself. A block recorded again is
// one that zygote left out (over a limit): the count of that is the block's
// priority, so the limits come to cut what no start needs.
constexpr unsigned MISSES_MAX = 50;
constexpr int64_t CHUNK_NS = 2'000'000;         // zygote's work between polls

int64_t now_ns() {
    timespec ts;
    host_clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec * 1'000'000'000LL + ts.tv_nsec;
}

// UTC wall time, as the guest's logcat shows it: for lining up logs.
std::string wall() {
    timespec ts;
    host_clock_gettime(CLOCK_REALTIME, &ts);
    struct tm tm;
    gmtime_r(&ts.tv_sec, &tm);
    char b[32];
    snprintf(b, sizeof b, "%02d:%02d:%02d.%03ld", tm.tm_hour, tm.tm_min, tm.tm_sec, ts.tv_nsec / 1'000'000);
    return b;
}

std::string read_file(const std::string& path) {
    std::string out;
    long fd = raw(__NR_openat, AT_FDCWD, reinterpret_cast<long>(path.c_str()), O_RDONLY | O_CLOEXEC);
    if (fd < 0) return out;
    char buf[65536];
    for (;;) {
        long n = raw(__NR_read, fd, reinterpret_cast<long>(buf), sizeof buf);
        if (n <= 0) break;
        out.append(buf, static_cast<size_t>(n));
    }
    raw(__NR_close, fd);
    return out;
}

bool write_file(const std::string& path, const std::string& data) {
    std::string tmp = path + "." + std::to_string(raw(__NR_getpid)) + ".tmp";
    long fd = raw(__NR_openat, AT_FDCWD, reinterpret_cast<long>(tmp.c_str()), O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC,
                  0600);
    if (fd < 0) return false;
    size_t done = 0;
    while (done < data.size()) {
        long n = raw(__NR_write, fd, reinterpret_cast<long>(data.data() + done), data.size() - done);
        if (n <= 0) break;
        done += static_cast<size_t>(n);
    }
    raw(__NR_close, fd);
    if (done != data.size() ||
        raw(__NR_renameat, AT_FDCWD, reinterpret_cast<long>(tmp.c_str()), AT_FDCWD,
            reinterpret_cast<long>(path.c_str())) != 0) {
        raw(__NR_unlinkat, AT_FDCWD, reinterpret_cast<long>(tmp.c_str()), 0);
        return false;
    }
    return true;
}

// An entry's numbers, "<file> <offset> <descriptor's upper half> <misses>"
// (decimal, hex, hex, decimal; records before 2026-12-22 have no misses),
// from [p, end). Not sscanf: bionic's measures the whole rest of
// the buffer for every call (15 s for one app's record).
bool parse_entry(const char* p, const char* end, unsigned& f, unsigned long long& off, unsigned& hi,
                 unsigned& misses) {
    auto num = [&](int base, uint64_t& v) {
        while (p < end && *p == ' ') p++;
        const char* start = p;
        v = 0;
        for (; p < end; p++) {
            int d;
            if (*p >= '0' && *p <= '9') d = *p - '0';
            else if (base == 16 && *p >= 'a' && *p <= 'f') d = *p - 'a' + 10;
            else break;
            v = v * base + d;
        }
        return p != start;
    };
    uint64_t a, b, c, d;
    if (!num(10, a) || !num(16, b) || !num(16, c)) return false;
    f = static_cast<unsigned>(a), off = b, hi = static_cast<unsigned>(c);
    misses = num(10, d) ? static_cast<unsigned>(std::min<uint64_t>(d, MISSES_MAX)) : 1;
    return true;
}

// The guest's file mappings, from the host's view of the arena.
struct Mapping {
    uint32_t start, end;  // guest addresses
    uint64_t off;
    std::string path;
};

// Nestbox's own loader has a new path with every update of the app, so the
// records name it by its size.
std::string record_path(const std::string& path) {
    size_t name = path.rfind('/') + 1;
    if (path.compare(name, 12, "libnb_loader") != 0) return path;
    struct stat st;
    if (stat(path.c_str(), &st) != 0) return path;
    return "@" + path.substr(name) + ":" + std::to_string(st.st_size);
}

std::vector<Mapping> file_mappings() {
    std::vector<Mapping> out;
    std::string maps = read_file("/proc/self/maps");
    size_t pos = 0;
    while (pos < maps.size()) {
        size_t eol = maps.find('\n', pos);
        if (eol == std::string::npos) eol = maps.size();
        std::string line = maps.substr(pos, eol - pos);
        pos = eol + 1;
        unsigned long start, end, off, inode;
        int path_at = 0;
        if (sscanf(line.c_str(), "%lx-%lx %*s %lx %*s %lu %n", &start, &end, &off, &inode, &path_at) != 4) continue;
        if (inode == 0 || path_at <= 0 || static_cast<size_t>(path_at) >= line.size() || line[path_at] != '/') continue;
        if (start < ARENA || end > ARENA + ARENA_SIZE) continue;
        std::string path = line.substr(path_at);
        if (path.size() > 10 && path.compare(path.size() - 10, 10, " (deleted)") == 0) continue;
        out.push_back({static_cast<uint32_t>(start - ARENA), static_cast<uint32_t>(end - ARENA), off, record_path(path)});
    }
    return out;
}

std::string comm_of(int tid) {
    std::string c = read_file("/proc/self/task/" + std::to_string(tid) + "/comm");
    while (!c.empty() && (c.back() == '\n' || c.back() == '\0')) c.pop_back();
    return c;
}

bool off_switch() {
    std::string dir = container_dir();
    return dir.empty() || raw(__NR_faccessat, AT_FDCWD, reinterpret_cast<long>((dir + "/a32-no-ahead").c_str()), F_OK) == 0;
}

// ---------------------------------------------------------------------------
// Recording, in zygote's children.

int64_t deadline_ns = 0;
std::atomic<bool> dumped{false};
std::mutex gone_lock;
std::vector<std::pair<std::string, uint64_t>> gone;  // (role, location) of threads that exited

// A thread's role: "main", or its name without digits ("GLThread 24" and
// "Binder:4711_2" change with every start).
std::string role_of(int tid) {
    if (tid == raw(__NR_getpid)) return "main";
    std::string r;
    for (char c : comm_of(tid))
        if (!isdigit(static_cast<unsigned char>(c))) r += c;
    while (!r.empty() && r.back() == ' ') r.pop_back();
    return r.empty() ? "?" : r;
}

const std::string START_ROLE = "+start";  // threads' blocks before they name themselves

void take_records(Thread* t, std::vector<std::pair<std::string, uint64_t>>& out) {
    uint32_t n = t->rec_n.load(std::memory_order_acquire);
    if (!n) return;
    std::string role = role_of(t->tid);
    // A thread that named itself: what it ran before is thread start code,
    // the same in every thread (start spares get it). The main thread's is
    // all "main".
    uint32_t start = role != "main" && t->rec_named != UINT32_MAX ? t->rec_named : 0;
    for (uint32_t i = 0; i < n; i++) out.emplace_back(i < start ? START_ROLE : role, t->rec[i]);
}

void dump() {
    std::string dir = container_dir();
    std::string name = comm_of(static_cast<int>(raw(__NR_getpid)));
    if (dir.empty() || name.empty() || name[0] == '<') return;  // not named yet
    if (name == "system_server") return;                           // see load_begin
    for (char& c : name)
        if (!isalnum(static_cast<unsigned char>(c)) && c != '.' && c != '_' && c != '-') c = '_';
    std::vector<std::pair<std::string, uint64_t>> recs;
    {
        std::lock_guard g(gone_lock);
        recs.swap(gone);
    }
    for_each_thread([](Thread* t, void* v) { take_records(t, *static_cast<std::vector<std::pair<std::string, uint64_t>>*>(v)); },
                    &recs);
    std::vector<Mapping> maps = file_mappings();

    // Entries: (role, file, offset in the file, the descriptor's upper half),
    // and in how many starts the block was translated.
    std::vector<std::string> roles, files;
    std::unordered_map<std::string, int> role_ix, file_ix;
    auto intern = [](std::vector<std::string>& v, std::unordered_map<std::string, int>& ix, const std::string& s) {
        auto [it, fresh] = ix.emplace(s, static_cast<int>(v.size()));
        if (fresh) v.push_back(s);
        return it->second;
    };
    std::map<std::tuple<int, int, uint64_t, uint32_t>, unsigned> entries;

    std::string path = dir + "/a32-ahead/" + name;
    std::string old = read_file(path);
    std::vector<int> old_files;
    size_t pos = 0;
    while (pos < old.size()) {
        size_t eol = old.find('\n', pos);
        if (eol == std::string::npos) eol = old.size();
        std::string line = old.substr(pos, eol - pos);
        pos = eol + 1;
        if (line.compare(0, 2, "F\t") == 0) {
            // (Before 2026-12-22 the loader was recorded by its path.)
            std::string f = line.substr(2);
            bool stale = f[0] == '/' && f.find("/libnb_loader") != std::string::npos;
            old_files.push_back(stale ? -1 : intern(files, file_ix, f));
            continue;
        }
        size_t a = line.find('\t');
        if (a == std::string::npos) continue;
        unsigned f;
        unsigned long long off;
        unsigned hi, misses;
        if (!parse_entry(line.c_str() + a + 1, line.c_str() + line.size(), f, off, hi, misses) || f >= old_files.size() ||
            old_files[f] < 0)
            continue;
        entries.emplace(std::make_tuple(intern(roles, role_ix, line.substr(0, a)), old_files[f], off, hi), misses);
    }
    size_t before = entries.size();

    std::set<std::tuple<int, int, uint64_t, uint32_t>> seen;
    for (auto& [role, loc] : recs) {
        uint32_t pc = static_cast<uint32_t>(loc);
        auto m = std::upper_bound(maps.begin(), maps.end(), pc, [](uint32_t p, const Mapping& x) { return p < x.start; });
        if (m == maps.begin()) continue;
        --m;
        if (pc >= m->end) continue;
        auto key = std::make_tuple(intern(roles, role_ix, role), intern(files, file_ix, m->path),
                                   uint64_t(m->off + (pc - m->start)), static_cast<uint32_t>(loc >> 32));
        // Once per start, however many threads of the role translated it.
        if (seen.insert(key).second) {
            unsigned& misses = entries[key];
            misses = std::min(misses + 1, MISSES_MAX);
        }
        if (entries.size() >= FILE_MAX) break;
    }

    std::string out;
    for (const auto& f : files) out += "F\t" + f + "\n";
    char buf[64];
    for (const auto& [key, misses] : entries) {
        const auto& [r, f, off, hi] = key;
        out += roles[r];
        snprintf(buf, sizeof buf, "\t%d %llx %x %u\n", f, static_cast<unsigned long long>(off), hi, misses);
        out += buf;
    }
    raw(__NR_mkdirat, AT_FDCWD, reinterpret_cast<long>((dir + "/a32-ahead").c_str()), 0700);
    bool ok = write_file(path, out);
    std::map<std::string, size_t> per_role;
    for (auto& [role, loc] : recs) per_role[role]++;
    std::vector<std::pair<size_t, std::string>> top;
    for (auto& [role, n] : per_role) top.emplace_back(n, role);
    std::sort(top.rbegin(), top.rend());
    std::string most;
    for (size_t i = 0; i < top.size() && i < 6; i++) most += " " + top[i].second + "=" + std::to_string(top[i].first);
    logf("ahead: %s: recorded %zu blocks, %zu new; %zu in all%s; most:%s\n", name.c_str(), recs.size(),
         entries.size() - before, entries.size(), ok ? "" : " (not written)", most.c_str());
}

// ---------------------------------------------------------------------------
// Translating ahead, in zygote.

// Spares (zygote makes them; its children take them).
constexpr size_t SPARES = 6;         // thread roles with a spare
// Zygote's memory: a translated block costs it about 1 KB (spec 9.5), so
// what it translates ahead has a budget (about 140 MB), the main threads' first.
constexpr size_t AHEAD_MAX = 130'000;  // blocks in all
// Each pass (after an app's start changed the records) chooses anew within
// AHEAD_MAX, and what earlier passes translated stays. This bounds the sum
// over zygote's life: without it zygote, and every app forked from it, grew
// with each new app started.
constexpr size_t AHEAD_TOTAL = 160'000;
constexpr size_t MAIN_MAX = 35'000;   // for the main threads
constexpr size_t SHARED_MAX = 120'000;  // in all, with one code cache per process
constexpr size_t SPARE_MAX = 15'000;  // per spare
// Start spares: a zygote child's first new threads start in one, with the
// threads' start code translated (their own spare comes when they name
// themselves). The app's main thread waits for several such starts.
constexpr size_t START_SPARES = 6;
constexpr size_t START_MAX = 6'000;   // per start spare
// A start spare also gets what the threads without a spare of their own run
// (Signal Catcher, JDWP, ART's daemons): the main thread waits for those too.
constexpr size_t START_MORE_MAX = 6'000;
constexpr size_t APPS_MAX = 16;       // records zygote reads

struct Spare {
    std::string role;
    Thread* t;
    bool taken = false;
};
std::mutex spares_lock;
std::vector<Spare> spares;
std::atomic<size_t> spares_free{0};  // in a zygote child: spares not taken

struct Todo {
    std::vector<std::pair<Thread*, uint64_t>> locs;  // (whose Jit, location)
    size_t next = 0;
    int64_t dir_mtime = -1;
    size_t done = 0;
    int64_t spent_ns = 0;
} todo;

int64_t dir_mtime() {
    struct stat st;
    std::string d = container_dir() + "/a32-ahead";
    if (raw(__NR_newfstatat, AT_FDCWD, reinterpret_cast<long>(d.c_str()), reinterpret_cast<long>(&st), 0) != 0) return -1;
    return st.st_mtim.tv_sec * 1'000'000'000LL + st.st_mtim.tv_nsec;
}

std::string normal_role(const char* s, size_t n) {
    std::string r;
    for (size_t i = 0; i < n; i++)
        if (!isdigit(static_cast<unsigned char>(s[i]))) r += s[i];
    while (!r.empty() && r.back() == ' ') r.pop_back();
    return r;
}

// Reading the records, a step at a time (zygote answers no request
// during a step): one app's record per step, then the choice.
struct Loader {
    bool active = false;
    std::vector<std::string> names;  // records still to read
    std::vector<Mapping> maps;       // zygote's, when the reading began
    std::unordered_map<std::string, std::vector<const Mapping*>> by_path;
    // role -> location -> the misses in all apps' records; role -> its apps
    std::unordered_map<std::string, std::unordered_map<uint64_t, uint32_t>> count;
    std::unordered_map<std::string, uint32_t> role_apps;
    size_t apps = 0;
    int64_t spent_ns = 0;
} loader;

// Begins reading the records of the apps started most recently.
void load_begin() {
    std::string dir = container_dir() + "/a32-ahead";
    loader = Loader{};
    std::vector<std::pair<int64_t, std::string>> recent;
    DIR* d = opendir(dir.c_str());
    if (!d) return;
    while (dirent* e = readdir(d)) {
        std::string n = e->d_name;
        if (n[0] == '.' || (n.size() > 4 && n.compare(n.size() - 4, 4, ".tmp") == 0)) continue;
        if (n == "system_server") continue;  // zygote forks it once, before translating ahead
        struct stat st;
        if (stat((dir + "/" + n).c_str(), &st) != 0) continue;
        recent.emplace_back(st.st_mtim.tv_sec, n);
    }
    closedir(d);
    std::sort(recent.rbegin(), recent.rend());
    if (recent.size() > APPS_MAX) recent.resize(APPS_MAX);
    for (auto& [mtime, n] : recent) loader.names.push_back(dir + "/" + n);
    loader.maps = file_mappings();
    for (const auto& m : loader.maps) loader.by_path[m.path].push_back(&m);
    loader.active = true;
}

// Reads one record: its blocks in files zygote has mapped executable.
void load_step() {
    std::string text = read_file(loader.names.back());
    loader.names.pop_back();
    loader.apps++;
    std::vector<const std::vector<const Mapping*>*> files;
    // A record lists each role's entries together: the role is looked up
    // once per run of lines.
    std::string raw_role;
    std::unordered_map<uint64_t, uint32_t>* counts = nullptr;
    std::set<std::string> roles_here;
    size_t pos = 0;
    while (pos < text.size()) {
        size_t eol = text.find('\n', pos);
        if (eol == std::string::npos) eol = text.size();
        const char* line = text.c_str() + pos;
        size_t len = eol - pos;
        pos = eol + 1;
        if (len > 2 && line[0] == 'F' && line[1] == '\t') {
            auto it = loader.by_path.find(std::string(line + 2, len - 2));
            files.push_back(it == loader.by_path.end() ? nullptr : &it->second);
            continue;
        }
        const char* tab = static_cast<const char*>(memchr(line, '\t', len));
        if (!tab) continue;
        size_t rlen = static_cast<size_t>(tab - line);
        if (raw_role.size() != rlen || memcmp(raw_role.data(), line, rlen) != 0) {
            raw_role.assign(line, rlen);
            std::string role = normal_role(line, rlen);
            if (role.empty() || role == "?") {
                counts = nullptr;
            } else {
                counts = &loader.count[role];
                if (roles_here.insert(role).second) loader.role_apps[role]++;
            }
        }
        if (!counts) continue;
        unsigned f;
        unsigned long long off;
        unsigned hi, misses;
        if (!parse_entry(tab + 1, line + len, f, off, hi, misses) || f >= files.size() || !files[f]) continue;
        for (const Mapping* m : *files[f]) {
            if (off < m->off || off >= m->off + (m->end - m->start)) continue;
            uint32_t pc = static_cast<uint32_t>(m->start + (off - m->off));
            if (space.allows(pc, 2, PROT_EXEC)) (*counts)[(uint64_t(hi) << 32) | pc] += misses;
            break;
        }
    }
}

// The work list: the main threads' blocks, most missed first, for zygote's
// own Jit; then those of the roles most apps have, for a spare each.
// Heap and resident memory before and after translating ahead (spec 9.5).
static long long m_heap0, m_rss0;
static void measure(long long& heap, long long& rss) {
    heap = static_cast<long long>(mallinfo().uordblks);
    std::string st = read_file("/proc/self/status");
    size_t p = st.find("VmRSS:");
    rss = p == std::string::npos ? 0 : atoll(st.c_str() + p + 6) * 1024;
}

static bool measure_log() {
    // The first pass only: later ones mostly find their blocks translated.
    static bool once = false;
    if (once) return true;
    once = true;
    long long h, r;
    measure(h, r);
    logf("ahead: zygote: heap +%lld KB, resident +%lld KB for %zu blocks\n", (h - m_heap0) / 1024, (r - m_rss0) / 1024, todo.locs.size());
    return true;
}

void load_finish(Thread* me) {
    measure(m_heap0, m_rss0);
    loader.active = false;
    todo.locs.clear();
    todo.next = 0;
    auto& count = loader.count;
    auto add = [](Thread* t, const std::unordered_map<uint64_t, uint32_t>& c, size_t max) {
        std::vector<std::pair<uint32_t, uint64_t>> v;
        v.reserve(c.size());
        for (auto& [loc, n] : c) v.emplace_back(n, loc);
        std::sort(v.begin(), v.end(), [](auto& a, auto& b) { return a.first != b.first ? a.first > b.first : a.second < b.second; });
        if (v.size() > max) v.resize(max);
        for (auto& [n, loc] : v) todo.locs.emplace_back(t, loc);
        return v.size();
    };
    if (shared_code) {
        // One code cache: every thread of every app starts with all of it, so
        // the blocks most missed, whichever threads ran them.
        std::unordered_map<uint64_t, uint32_t> all;
        for (auto& [role, c] : count)
            for (auto& [loc, n] : c) all[loc] += n;
        size_t n = add(me, all, SHARED_MAX);
        logf("ahead: zygote %s: %zu apps; %zu of %zu blocks for the shared cache; read in %lld ms of steps\n", wall().c_str(),
             loader.apps, n, all.size(), static_cast<long long>(loader.spent_ns / 1'000'000));
        loader = Loader{};
        return;
    }
    size_t main_n = count.count("main") ? add(me, count["main"], MAIN_MAX) : 0;
    size_t budget = AHEAD_MAX - main_n;
    // By how many apps have the role (RenderThread: every app with a
    // window; a provider's worker: one), then by its blocks.
    // Start spares first: every thread of every app starts in that code.
    size_t n_starts = START_SPARES;
    std::string want_starts = read_file(container_dir() + "/a32-ahead-starts");
    if (!want_starts.empty() && isdigit(static_cast<unsigned char>(want_starts[0])))
        n_starts = strtoul(want_starts.c_str(), nullptr, 10);
    std::vector<std::tuple<uint32_t, size_t, std::string>> roles;
    for (auto& [role, c] : count)
        if (role != "main" && role != START_ROLE) roles.emplace_back(loader.role_apps[role], c.size(), role);
    std::sort(roles.rbegin(), roles.rend());
    // The container's `a32-ahead-spares` may say how many (memory: each
    // costs zygote about 1 KB per block).
    size_t n_spares = SPARES;
    std::string want = read_file(container_dir() + "/a32-ahead-spares");
    if (!want.empty() && isdigit(static_cast<unsigned char>(want[0]))) n_spares = strtoul(want.c_str(), nullptr, 10);
    std::unordered_map<uint64_t, uint32_t> more;
    for (size_t i = n_spares; i < roles.size(); i++) {
        auto& [apps, size, role] = roles[i];
        if (apps * 2 < loader.apps) continue;  // one app's own threads
        for (auto& [loc, n] : count[role])
            if (!count[START_ROLE].count(loc)) more[loc] += n;
    }
    if (roles.size() > n_spares) roles.resize(n_spares);
    size_t start_n = 0, more_n = 0, starts = 0;
    if (count.count(START_ROLE)) {
        std::vector<Thread*> have;
        {
            std::lock_guard g(spares_lock);
            for (auto& sp : spares)
                if (sp.role == START_ROLE) have.push_back(sp.t);
            while (have.size() < n_starts) {
                have.push_back(new_spare_thread());
                spares.push_back({START_ROLE, have.back()});
            }
        }
        for (Thread* s : have) {
            if (budget < 1000) break;
            start_n = add(s, count[START_ROLE], std::min(START_MAX, budget));
            budget -= start_n;
            more_n = add(s, more, std::min(START_MORE_MAX, budget));
            budget -= more_n;
            starts++;
        }
    }
    std::string spare_text;
    for (auto& [apps, size, role] : roles) {
        // Every app starts two binder threads; other roles one, mostly.
        for (size_t copy = 0; copy < (role == "Binder:_" ? 2 : 1); copy++) {
            if (budget < 1000) break;
            Thread* s = nullptr;
            {
                std::lock_guard g(spares_lock);
                size_t seen = 0;
                for (auto& sp : spares)
                    if (sp.role == role && seen++ == copy) s = sp.t;
                if (!s) {
                    s = new_spare_thread();
                    spares.push_back({role, s});
                }
            }
            size_t n = add(s, count[role], std::min(SPARE_MAX, budget));
            budget -= n;
            spare_text += " " + role + "=" + std::to_string(n) + "/" + std::to_string(apps);
        }
    }
    logf("ahead: zygote %s: %zu apps; main=%zu; start spares %zu x (%zu+%zu); spares (blocks/apps):%s; read in %lld ms of steps\n",
         wall().c_str(), loader.apps, main_n, starts, start_n, more_n, spare_text.c_str(),
         static_cast<long long>(loader.spent_ns / 1'000'000));
    loader = Loader{};
}

// Zygote's main thread about to wait with no timeout for its next request:
// ppoll from Android 5 (Os.poll), _newselect in 4.4 (selectReadable).
bool is_zygote_idle_poll(Thread* t) {
    auto& r = t->jit->Regs();
    return ((r[7] == 336 && r[2] == 0) || (r[7] == 142 && r[4] == 0)) && t->tid == raw(__NR_getpid);
}

// Whether that call would return at once: a request waits.
bool request_waiting(Thread* t) {
    auto& r = t->jit->Regs();
    timespec zero{0, 0};
    if (r[7] == 336) return raw(__NR_ppoll, hp(r[0]), r[1], reinterpret_cast<long>(&zero), 0, 0) != 0;
    // _newselect(nfds, read, write, except, NULL), on copies of the sets
    // (select writes them). A set is bits in little-endian words: the
    // guest's 32-bit words and the host's 64-bit ones are the same bytes.
    uint32_t nfds = r[0];
    if (nfds > 1024) return true;
    uint64_t sets[3][16] = {};
    long ptr[3] = {};
    for (int i = 0; i < 3; i++) {
        if (!r[1 + i]) continue;
        memcpy(sets[i], g2h(r[1 + i]), (nfds + 31) / 32 * 4);
        ptr[i] = reinterpret_cast<long>(sets[i]);
    }
    return raw(__NR_pselect6, nfds, ptr[0], ptr[1], ptr[2], reinterpret_cast<long>(&zero), 0) != 0;
}

}  // namespace

// ---------------------------------------------------------------------------

void ahead_fork_child() {
    is_zygote = false;
    todo = Todo{};
    // Whatever thread held these in zygote does not exist here.
    new (&spares_lock) std::mutex;
    new (&gone_lock) std::mutex;
    size_t n = 0;
    for (auto& s : spares) n += !s.taken;
    spares_free = n;
    if (off_switch()) return;
    gone.clear();
    Thread* t = self;
    t->rec_n.store(0, std::memory_order_relaxed);
    deadline_ns = now_ns() + RECORD_NS;
    dumped = false;
    ahead_recording = true;
}

void ahead_record(Thread* t, uint64_t loc) {
    if (!t->rec) {
        void* p = mmap(nullptr, REC_MAX * sizeof(uint64_t), PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (p == MAP_FAILED) return;
        t->rec = static_cast<uint64_t*>(p);
    }
    uint32_t n = t->rec_n.load(std::memory_order_relaxed);
    if (n < REC_MAX) {
        t->rec[n] = loc;
        t->rec_n.store(n + 1, std::memory_order_release);
    }
    ahead_check();
}

void ahead_check() {
    if (now_ns() < deadline_ns || dumped.exchange(true)) return;
    ahead_recording = false;
    // On a thread of its own: the dump takes a few tenths of a second in a
    // big app, which the guest thread whose call found the time up would
    // otherwise spend stopped, in the middle of whatever it was doing (apps
    // race their own threads; see quirks.cpp). No guest signal may reach
    // the thread (it has no `self`): all blocked, as it inherits the mask.
    sigset_t all, prev;
    sigfillset(&all);
    pthread_sigmask(SIG_SETMASK, &all, &prev);
    pthread_attr_t a;
    pthread_attr_init(&a);
    pthread_attr_setdetachstate(&a, PTHREAD_CREATE_DETACHED);
    pthread_t th;
    bool ok = pthread_create(&th, &a, [](void*) -> void* {
        dump();
        return nullptr;
    }, nullptr) == 0;
    pthread_attr_destroy(&a);
    pthread_sigmask(SIG_SETMASK, &prev, nullptr);
    if (!ok) dump();
}

void ahead_thread_exit(Thread* t) {
    if (!ahead_recording.load(std::memory_order_relaxed)) return;
    std::vector<std::pair<std::string, uint64_t>> mine;
    take_records(t, mine);
    std::lock_guard g(gone_lock);
    gone.insert(gone.end(), mine.begin(), mine.end());
}

void ahead_free(Thread* t) {
    if (t->rec) munmap(t->rec, REC_MAX * sizeof(uint64_t));
    t->rec = nullptr;
}

bool ahead_spares_left() { return !is_zygote && spares_free.load(std::memory_order_relaxed) > 0; }

Thread* ahead_named(Thread* t) {
    if (!ahead_spares_left()) return t;
    std::string role = role_of(t->tid);
    if (role == "main") return t;
    Thread* s = nullptr;
    {
        std::lock_guard g(spares_lock);
        for (auto& sp : spares)
            if (!sp.taken && sp.role == role) {
                sp.taken = true;
                s = sp.t;
                break;
            }
    }
    if (!s) return t;
    spares_free--;
    if (ahead_recording.load(std::memory_order_relaxed) || trace) logf("ahead: thread %d (%s) takes its spare\n", t->tid, role.c_str());
    return adopt_spare(t, s);
}

Thread* ahead_start_spare() {
    if (!ahead_spares_left()) return nullptr;
    Thread* s = nullptr;
    {
        std::lock_guard g(spares_lock);
        for (auto& sp : spares)
            if (!sp.taken && sp.role == START_ROLE) {
                sp.taken = true;
                s = sp.t;
                break;
            }
    }
    if (!s) return nullptr;
    spares_free--;
    if (ahead_recording.load(std::memory_order_relaxed) || trace) logf("ahead: a new thread takes a start spare\n");
    return s;
}

bool ahead_cpu_reserved(size_t cpu) {
    for (auto& s : spares)
        if (!s.taken && s.t->cpu == cpu) return true;
    return false;
}

void ahead_for_each_spare(void (*f)(Thread*, void*), void* arg) {
    std::lock_guard g(spares_lock);
    for (auto& s : spares)
        if (!s.taken) f(s.t, arg);
}

bool ahead_wanted(Thread* t) {
    if (!is_zygote || ahead_blocks >= AHEAD_TOTAL || !is_zygote_idle_poll(t)) return false;
    if (loader.active || todo.next < todo.locs.size()) return true;
    if (off_switch()) return false;
    int64_t m = dir_mtime();
    return m >= 0 && m != todo.dir_mtime;
}

void ahead_idle(Thread* t) {
    if (!ahead_wanted(t)) return;
    int64_t m = dir_mtime();
    if (m != todo.dir_mtime) {
        todo.dir_mtime = m;
        load_begin();
    }
    Thread* last = nullptr;
    int64_t entered = now_ns();
    while (loader.active || todo.next < todo.locs.size()) {
        if (t->fault_sig || t->pending.load(std::memory_order_relaxed) || t->has_deferred) return;
        if (request_waiting(t)) {
            if (now_ns() - entered > 50'000'000)
                logf("ahead: zygote %s: a request after %lld ms of work\n", wall().c_str(),
                     static_cast<long long>((now_ns() - entered) / 1'000'000));
            return;
        }
        if (loader.active) {
            int64_t start = now_ns();
            if (loader.names.empty()) {
                load_finish(t);
            } else {
                load_step();
                loader.spent_ns += now_ns() - start;
            }
            continue;
        }
        int64_t start = now_ns(), stop = start + CHUNK_NS;
        do {
            auto [target, loc] = todo.locs[todo.next];
            if (target != last) {
                if (target != t) apply_invalidations(target);  // a spare: what zygote invalidated since
                last = target;
            }
            todo.next++;
            todo.done++;
            ahead_translating = true;
            bool room = target->jit->Precompile(loc);
            ahead_translating = false;
            if (ahead_blocks >= AHEAD_TOTAL) {
                logf("ahead: zygote %s: %zu blocks translated ahead, no more until it restarts\n", wall().c_str(), ahead_blocks);
                todo.locs = {};
                todo.next = 0;
                return;
            }
            if (!room) {
                logf("ahead: zygote: a code cache is nearly full after %zu blocks\n", todo.done);
                while (todo.next < todo.locs.size() && todo.locs[todo.next].first == target) todo.next++;
            }
        } while (todo.next < todo.locs.size() && now_ns() < stop);
        todo.spent_ns += now_ns() - start;
        if (todo.next == todo.locs.size() && shared_code) {
            auto [caches, bytes] = SharedCodeSize(*shared_code);
            logf("ahead: zygote %s: %zu code cache(s), %zu KB of code\n", wall().c_str(), caches, bytes >> 10);
        }
        if (todo.next == todo.locs.size() && measure_log())
            logf("ahead: zygote %s: translated ahead, %zu blocks looked at and %zu translated in all, %lld ms\n", wall().c_str(), todo.done, ahead_blocks,
                 static_cast<long long>(todo.spent_ns / 1'000'000));
    }
}

}  // namespace a32
