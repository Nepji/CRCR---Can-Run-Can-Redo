#include "crcr.h"

// Stubs until task 0028.
void Crcr::plan(const QString &, const QString &, bool) { emit finished(); }
void Crcr::start(const QString &, const QString &, bool) { emit finished(); }
void Crcr::open(const QString &) { emit finished(); }
