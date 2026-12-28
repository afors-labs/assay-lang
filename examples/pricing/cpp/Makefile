# The subject the driver runs: `make`.
CXXFLAGS ?= -std=c++17 -O2 -Wall -Wextra -Wpedantic -Werror

subject: pricing.cpp ../../../drivers/cpp/assay_driver.hpp
	$(CXX) $(CXXFLAGS) -I../../../drivers/cpp pricing.cpp -o subject
