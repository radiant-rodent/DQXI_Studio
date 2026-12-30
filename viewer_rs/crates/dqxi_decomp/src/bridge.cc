// The decompiler core behind three plain functions: open a program, decompile one function, free the text.
#include "libdecomp.hh"
#include "sleigh_arch.hh"
#include <cstring>
#include <sstream>
using namespace ghidra;
using std::map;
using std::ostringstream;
using std::string;
using std::vector;

namespace {
const uintb BASE = 0x100000;

struct Image : LoadImage {
  const uint1 *data; uintb size;
  Image(const uint1 *d, uintb n) : LoadImage("code"), data(d), size(n) {}
  void loadFill(uint1 *to, int4 n, const Address &at) override {
    uintb o = at.getOffset();
    if (o < BASE || o >= BASE + size) throw DataUnavailError("outside of the program");
    for (int4 i = 0; i < n; ++i) { uintb q = o - BASE + i; to[i] = q < size ? data[q] : 0; }
  }
  string getArchType() const override { return "flat"; }
  void adjustVma(long) override {}
};

struct Program : SleighArchitecture {
  struct Function { Funcdata *data; uintb size; bool thumb, seen; };
  const uint1 *code; uintb size;
  map<uintb, Function> functions;
  ostringstream messages;
  Program(const uint1 *c, uintb n) : SleighArchitecture("code", "ARM:LE:32:v6:default", &messages), code(c), size(n) {}
  void buildLoader(DocumentStorage &) override { collectSpecFiles(*errorstream); loader = new Image(code, size); }
  void resolveArchitecture() override { archid = getTarget(); SleighArchitecture::resolveArchitecture(); }
  // the names Ghidra itself shows: they also give the variables their names (iVar1, puVar2)
  void buildCoreTypes(DocumentStorage &) override {
    struct T { const char *name; int4 size; type_metatype kind; bool chars; };
    static const T all[] = {
      {"void", 1, TYPE_VOID, false}, {"bool", 1, TYPE_BOOL, false},
      {"byte", 1, TYPE_UINT, false}, {"ushort", 2, TYPE_UINT, false}, {"uint3", 3, TYPE_UINT, false}, {"uint", 4, TYPE_UINT, false}, {"ulonglong", 8, TYPE_UINT, false},
      {"sbyte", 1, TYPE_INT, false}, {"short", 2, TYPE_INT, false}, {"int3", 3, TYPE_INT, false}, {"int", 4, TYPE_INT, false}, {"longlong", 8, TYPE_INT, false},
      {"float", 4, TYPE_FLOAT, false}, {"double", 8, TYPE_FLOAT, false},
      {"undefined1", 1, TYPE_UNKNOWN, false}, {"undefined2", 2, TYPE_UNKNOWN, false}, {"undefined3", 3, TYPE_UNKNOWN, false}, {"undefined4", 4, TYPE_UNKNOWN, false},
      {"undefined5", 5, TYPE_UNKNOWN, false}, {"undefined6", 6, TYPE_UNKNOWN, false}, {"undefined7", 7, TYPE_UNKNOWN, false}, {"undefined8", 8, TYPE_UNKNOWN, false},
      {"code", 1, TYPE_CODE, false}, {"char", 1, TYPE_INT, true}, {"wchar16", 2, TYPE_INT, true}, {"wchar32", 4, TYPE_INT, true}};
    for (const T &t : all) types->setCoreType(t.name, t.size, t.kind, t.chars);
    types->cacheCoreTypes();
  }

  uint4 word(uintb at, int4 n) const {
    uint4 w = 0;
    if (at >= BASE && at + n <= BASE + size) memcpy(&w, code + (at - BASE), n);
    return w;
  }

  // a jump to the start of another function is a call and a return
  void tailCalls(uintb at, const Function &f) {
    int4 step = f.thumb ? 2 : 4;
    for (uintb q = at; q + step <= at + f.size; q += step) {
      uint4 w = word(q, step);
      uintb to = 0;
      if (f.thumb) { if ((w & 0xf800) == 0xe000) to = q + 4 + (((int4)(w << 21)) >> 20); }
      else if ((w >> 24) == 0xea) to = q + 8 + (((int4)(w << 8)) >> 6);
      if (to && to != at && functions.count(to)) f.data->getOverride().insertFlowOverride(Address(getDefaultCodeSpace(), q), "callreturn");
    }
  }

  string decompile(uintb at) {
    auto it = functions.find(at);
    if (it == functions.end()) return "/* ERROR no function starts here */\n";
    Function &f = it->second;
    AddrSpace *ram = getDefaultCodeSpace();
    if (!f.seen) { f.seen = true; tailCalls(at, f); }
    string text;
    // when the list is wrong about ARM or Thumb the code makes no sense: then the other one is tried
    for (int turn = 0; turn < 3; ++turn) {
      ostringstream o;
      try {
        clearAnalysis(f.data);
        allacts.getCurrent()->reset(*f.data);
        int4 r = allacts.getCurrent()->perform(*f.data);
        print->setOutputStream(&o);
        if (r < 0) o << "/* stopped */\n";
        print->docFunction(f.data);
      } catch (LowlevelError &e) { o << "/* ERROR " << e.explain << " */\n"; }
      clearAnalysis(f.data);
      string now = o.str();
      bool bad = now.find("ad instruction") != string::npos || now.find("/* ERROR") != string::npos;
      if (turn == 0 || !bad) text = now;
      if (!bad || !f.thumb || (at & 3) || turn == 2) break;
      context->setVariableRegion("TMode", Address(ram, at), Address(ram, at + f.size), turn == 0 ? 0 : 1);
      if (turn == 1) break;
    }
    return text;
  }
};

char *copy(const string &s, uint4 *n) {
  char *p = (char *)malloc(s.size() + 1);
  memcpy(p, s.c_str(), s.size() + 1);
  *n = (uint4)s.size();
  return p;
}
}

extern "C" {
// functions: address, size and 1 for Thumb, one after the other
void *dec_open(const char *spec, const unsigned char *code, unsigned size, const unsigned *functions, unsigned count, char **error, unsigned *error_size) {
  string why;
  try {
    startDecompilerLibrary(vector<string>{spec});
    Program *p = new Program(code, size);
    try {
      DocumentStorage none;
      p->init(none);
      AddrSpace *ram = p->getDefaultCodeSpace();
      Scope *all = p->symboltab->getGlobalScope();
      for (unsigned i = 0; i < count; ++i) {
        uintb at = functions[3 * i], n = functions[3 * i + 1];
        bool thumb = functions[3 * i + 2] != 0;
        char name[16];
        snprintf(name, sizeof name, "FUN_%08x", (unsigned)at);
        p->functions[at] = Program::Function{all->addFunction(Address(ram, at), name)->getFunction(), n, thumb, false};
        if (thumb) p->context->setVariableRegion("TMode", Address(ram, at), Address(ram, at + n), 1);
      }
      return p;
    } catch (...) { why = p->messages.str(); delete p; throw; }
  } catch (LowlevelError &e) { why += e.explain; } catch (DecoderError &e) { why += e.explain; } catch (std::exception &e) { why += e.what(); }
  *error = copy(why, error_size);
  return nullptr;
}

char *dec_run(void *program, unsigned at, unsigned *size) {
  string s;
  try { s = ((Program *)program)->decompile(at); }
  catch (LowlevelError &e) { s = "/* ERROR " + e.explain + " */\n"; }
  catch (DecoderError &e) { s = "/* ERROR " + e.explain + " */\n"; }
  catch (std::exception &e) { s = string("/* ERROR ") + e.what() + " */\n"; }
  return copy(s, size);
}

void dec_free(char *text) { free(text); }
}
