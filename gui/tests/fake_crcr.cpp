// Stands in for `crcr` in the tests; everything it does is steered by files in $FAKE_DIR.
#include <unistd.h>

#include <chrono>
#include <csignal>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <iterator>
#include <string>
#include <thread>

namespace fs = std::filesystem;
static volatile std::sig_atomic_t stop = 0;

static void put(const fs::path &file, const std::string &data)
{
    const fs::path part = file.string() + ".part";
    std::ofstream(part, std::ios::binary) << data;
    fs::rename(part, file);
}

int main(int argc, char *argv[])
{
    const char *env = std::getenv("FAKE_DIR");
    if (!env || argc < 3)
        return 2;
    const fs::path dir = env;
    std::signal(SIGTERM, fs::exists(dir / "stubborn") ? SIG_IGN : +[](int) { stop = 1; });

    std::string args, name = argv[2];
    for (int i = 1; i < argc; ++i) {
        args.append(argv[i]).push_back('\0');
        if (std::string(argv[i]) == "--plan")
            name = "plan";
    }
    put(dir / "args", args);
    put(dir / "cwd", fs::current_path().string());

    std::ifstream file(dir / name, std::ios::binary);
    const std::string answer{std::istreambuf_iterator<char>(file), {}};
    std::cout << answer.substr(0, answer.size() / 2) << std::flush;
    std::this_thread::sleep_for(std::chrono::milliseconds(20));
    std::cout << answer.substr(answer.size() / 2) << std::flush;
    std::cerr << std::string(1 << 20, 'e');
    put(dir / "pid", std::to_string(getpid()));

    if (fs::exists(dir / "crash"))
        std::raise(SIGKILL);
    while (fs::exists(dir / "wait") && !stop)
        std::this_thread::sleep_for(std::chrono::milliseconds(10));
    return stop ? 143 : 0;
}
