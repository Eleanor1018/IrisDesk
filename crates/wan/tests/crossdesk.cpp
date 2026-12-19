// Optional, offline contract fixture linked against CrossDesk's negotiation
// target. Sessions are local handles. No network sockets or persistent users.
#include <array>
#include <iostream>
#include <memory>
#include <string>

#include "device_db_manager.h"
#include "log.h"
#include "signal_negotiation.h"
#include "transmission_manager.h"

int main() {
    get_logger()->set_level(spdlog::level::off);
    DeviceDBManager db(":memory:");
    auto routes = std::make_shared<TransmissionManager>();
    SignalNegotiation server(routes, &db);
    const std::array sessions{
        std::make_shared<int>(0), std::make_shared<int>(1), std::make_shared<int>(2)};

    json replies;
    server.SetSendMsgCallback([&](websocketpp::connection_hdl target, json message) {
        auto index = std::static_pointer_cast<int>(target.lock());
        replies.push_back({{"session", *index}, {"data", message}});
    });

    std::string line;
    while (std::getline(std::cin, line)) {
        const auto wire = json::parse(line);
        const auto session = sessions.at(wire.at("session").get<size_t>());
        const auto& request = wire.at("data");
        replies = json::array();
        if (request["type"] == "login") {
            server.login_user(session, request);
        } else if (request["type"] == "device_invite") {
            server.ManageInvite(session, request, "127.0.0.1", {});
        } else if (request["type"] == "join_transmission") {
            server.join_transmission(session, request);
        } else {
            return 2;
        }
        std::cout << replies.dump() << std::endl;
    }
}
