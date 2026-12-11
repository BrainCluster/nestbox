// Loading 32-bit ELF files into the arena and the initial stack, as the
// kernel does for a compat task.
#include "a32.h"

#include <elf.h>
#include <errno.h>
#include <fcntl.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <unistd.h>

namespace a32 {

std::vector<uint32_t> guest_auxv;
ArgBlock guest_args;
uint32_t guest_start_stack;

Image load_elf(const std::string& path, bool is_interp) {
    int fd = open(path.c_str(), O_RDONLY | O_CLOEXEC);
    if (fd < 0) die("cannot open %s: %s", path.c_str(), strerror(errno));
    Elf32_Ehdr eh;
    if (pread(fd, &eh, sizeof eh, 0) != sizeof eh || memcmp(eh.e_ident, ELFMAG, SELFMAG) != 0 ||
        eh.e_ident[EI_CLASS] != ELFCLASS32 || eh.e_machine != EM_ARM)
        die("%s is not a 32-bit ARM ELF file", path.c_str());
    std::vector<Elf32_Phdr> ph(eh.e_phnum);
    ssize_t want = ph.size() * sizeof(Elf32_Phdr);
    if (pread(fd, ph.data(), want, eh.e_phoff) != want) die("%s: short program headers", path.c_str());

    Image img;
    uint32_t lo = UINT32_MAX, hi = 0;
    for (auto& p : ph) {
        if (p.p_type == PT_INTERP && !is_interp) {
            std::string s(p.p_filesz, '\0');
            if (pread(fd, s.data(), p.p_filesz, p.p_offset) == ssize_t(p.p_filesz)) img.interp = s.c_str();
        }
        if (p.p_type != PT_LOAD) continue;
        lo = std::min(lo, p.p_vaddr & ~(PAGE - 1));
        hi = std::max<uint32_t>(hi, page_up(uint64_t(p.p_vaddr) + p.p_memsz));
    }
    std::lock_guard g(space.lock);
    if (eh.e_type == ET_DYN) {
        uint32_t at = space.find(hi - lo);
        if (!at) die("no room for %s", path.c_str());
        img.bias = at - lo;
    }
    for (auto& p : ph) {
        if (p.p_type != PT_LOAD) continue;
        uint32_t start = (p.p_vaddr & ~(PAGE - 1)) + img.bias;
        uint32_t file_end = p.p_vaddr + p.p_filesz + img.bias;
        uint32_t mem_end = page_up(uint64_t(p.p_vaddr) + p.p_memsz + img.bias);
        int prot = (p.p_flags & PF_R ? PROT_READ : 0) | (p.p_flags & PF_W ? PROT_WRITE : 0) |
                   (p.p_flags & PF_X ? PROT_EXEC : 0);
        int hprot = (prot & ~PROT_EXEC) | PROT_WRITE;
        uint32_t off = p.p_offset & ~(PAGE - 1);
        if (p.p_filesz) {
            if (mmap(g2h(start), page_up(file_end - start), hprot, MAP_PRIVATE | MAP_FIXED, fd, off) == MAP_FAILED)
                die("map %s: %s", path.c_str(), strerror(errno));
            if (p.p_memsz > p.p_filesz) memset(g2h(file_end), 0, page_up(file_end) - file_end);
        }
        uint32_t anon = p.p_filesz ? page_up(file_end) : start;
        if (mem_end > anon &&
            mmap(g2h(anon), mem_end - anon, hprot, MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS, -1, 0) == MAP_FAILED)
            die("bss %s: %s", path.c_str(), strerror(errno));
        mprotect(g2h(start), mem_end - start, prot & ~PROT_EXEC);
        space.add(start, mem_end, prot);
        img.end = std::max(img.end, mem_end);
    }
    for (auto& p : ph)
        if (p.p_type == PT_PHDR) img.phdr = p.p_vaddr + img.bias;
    if (!img.phdr)
        for (auto& p : ph)
            if (p.p_type == PT_LOAD && p.p_offset == 0) img.phdr = p.p_vaddr + img.bias + eh.e_phoff;
    img.phnum = eh.e_phnum;
    img.entry = eh.e_entry + img.bias;
    close(fd);
    return img;
}

// HWCAP bits (arch/arm/include/uapi/asm/hwcap.h) for what Dynarmic runs:
// SWP HALF THUMB FAST_MULT VFP EDSP NEON VFPv3 TLS VFPv4 IDIVA IDIVT VFPD32 LPAE.
constexpr uint32_t HWCAP = 1 | 2 | 4 | 16 | 64 | 128 | 4096 | 8192 | 32768 | 65536 | 131072 | 262144 | 524288 | 1048576;
// HWCAP2: AES SHA2 CRC32, the ARMv8 extensions Dynarmic's A32 decoder
// translates (not PMULL, VMULL.P64, nor SHA1). Never 0: with 0, BoringSSL
// and others read the features from /proc/cpuinfo, which lists the 64-bit
// CPU's (pmull sha1 too), and Android 11's 32-bit BoringSSL self test died
// on an instruction Dynarmic does not translate (the boot then rebooted).
constexpr uint32_t HWCAP2 = 1 | 8 | 16;

uint32_t build_stack(const Image& exe, const Image* interp, const std::vector<std::string>& args, char** envp,
                     const std::string& execfn) {
    if (mmap(g2h(STACK_TOP - STACK_SIZE), STACK_SIZE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS,
             -1, 0) == MAP_FAILED)
        die("stack: %s", strerror(errno));
    {
        std::lock_guard g(space.lock);
        space.add(STACK_TOP - STACK_SIZE, STACK_TOP, PROT_READ | PROT_WRITE);
    }
    uint32_t sp = STACK_TOP;
    auto push_str = [&](const std::string& s) {
        sp -= s.size() + 1;
        memcpy(g2h(sp), s.c_str(), s.size() + 1);
        return sp;
    };
    uint32_t execfn_at = push_str(execfn);
    // The argument and environment strings in order, one after the other,
    // as the kernel lays them out: the arm32 loader passes its own argument
    // strings on to the guest program, which may overwrite them to rename
    // itself (Android's setArgV0); sync_cmdline copies that block to
    // nb-a32's own arguments, which /proc/<pid>/cmdline shows.
    size_t block = 0;
    for (auto& a : args) block += a.size() + 1;
    size_t arg_block = block;
    for (char** e = envp; *e; ++e) block += strlen(*e) + 1;
    sp -= block;
    uint32_t at = sp;
    std::vector<uint32_t> argv, envv;
    auto put = [&](const char* s, size_t n) {
        memcpy(g2h(at), s, n + 1);
        uint32_t r = at;
        at += n + 1;
        return r;
    };
    for (auto& a : args) argv.push_back(put(a.c_str(), a.size()));
    for (char** e = envp; *e; ++e) envv.push_back(put(*e, strlen(*e)));
    guest_args = {sp, static_cast<uint32_t>(arg_block)};
    uint32_t platform = push_str("v7l");
    sp &= ~15u;
    sp -= 16;
    uint32_t random = sp;
    arc4random_buf(g2h(random), 16);

    guest_auxv = {
        AT_PHDR, exe.phdr, AT_PHENT, sizeof(Elf32_Phdr), AT_PHNUM, exe.phnum, AT_PAGESZ, PAGE,
        AT_BASE, interp ? interp->bias : 0, AT_FLAGS, 0, AT_ENTRY, exe.entry,
        AT_UID, uint32_t(getuid()), AT_EUID, uint32_t(geteuid()), AT_GID, uint32_t(getgid()), AT_EGID, uint32_t(getegid()),
        AT_HWCAP, HWCAP, AT_HWCAP2, HWCAP2, AT_CLKTCK, 100, AT_PLATFORM, platform, AT_SECURE, 0,
        AT_RANDOM, random, AT_EXECFN, execfn_at, AT_NULL, 0,
    };
    std::vector<uint32_t> words;
    words.push_back(argv.size());
    words.insert(words.end(), argv.begin(), argv.end());
    words.push_back(0);
    words.insert(words.end(), envv.begin(), envv.end());
    words.push_back(0);
    words.insert(words.end(), guest_auxv.begin(), guest_auxv.end());
    sp -= words.size() * 4;
    sp &= ~15u;
    memcpy(g2h(sp), words.data(), words.size() * 4);
    guest_start_stack = sp;
    return sp;
}

}  // namespace a32
