// For check.sh: a Qt plugin that writes its own path to the file $MARK when it is loaded, and does nothing else.
#include <QObject>
#include <QtPlugin>

#include <cstdio>
#include <cstdlib>
#include <dlfcn.h>

__attribute__((constructor)) static void mark()
{
    Dl_info info;
    const char *name = getenv("MARK");
    if (!name || !dladdr(reinterpret_cast<void *>(&mark), &info))
        return;
    if (FILE *file = fopen(name, "a")) {
        fprintf(file, "%s\n", info.dli_fname);
        fclose(file);
    }
}

class Planted : public QObject
{
    Q_OBJECT
    Q_PLUGIN_METADATA(IID PLANTED_IID FILE "planted.json")
};
#include "planted.moc"
