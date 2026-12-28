CXXFLAGS ?= -std=c++17 -O1 -Wall -Wextra -Wpedantic -Werror

test: test.cpp assay_driver.hpp
	$(CXX) $(CXXFLAGS) test.cpp -o test-driver && ./test-driver
.PHONY: test
