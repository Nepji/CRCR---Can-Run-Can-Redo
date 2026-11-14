//! Real sandboxes: every test is `#[ignore]`. Run them outside any other sandbox.
mod sandbox {
    mod terminal;
    mod world;
    mod launch {
        mod cleanup;
        mod display;
        mod doctor;
        mod handler;
        mod join;
        mod once;
        mod open;
        mod replaced;
    }
    mod limits {
        mod no_net;
        mod no_share;
    }
    mod access {
        mod grant;
    }
    mod windows {
        mod drive_c;
        mod files;
        mod proton;
        mod replace;
        mod wine;
    }
    mod hostile {
        mod channel;
        mod display;
        mod doctor;
        mod expect;
        mod kernel;
        mod network;
        mod own_place;
        mod pins;
        mod sound;
        mod take_out;
    }
}
