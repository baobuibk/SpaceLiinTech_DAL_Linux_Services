DEPLOY_DIR ?= ../deploy/usb_cam
SOURCE = files/usb_cam.py
CONFIG = files/usb-cam.json
TARGET = build-target/usb_cam

.PHONY: all check target deploy

all: target

check:
	bash -n files/chup_yocto.sh
	python3 -m unittest discover -s tests -q

$(TARGET): $(SOURCE) $(CONFIG) files/chup_yocto.sh build_bundle.py
	install -d build-target
	python3 build_bundle.py $(SOURCE) $(CONFIG) $(TARGET)
	chmod 0755 $(TARGET)

build-target/usb_video: files/usb_video.c build-video.sh
	install -d build-target
	bash build-video.sh $@

target: check $(TARGET) build-target/usb_video

deploy: target
	install -d "$(DEPLOY_DIR)"
	install -m 0755 $(TARGET) "$(DEPLOY_DIR)/usb_cam"
	install -m 0755 build-target/usb_video "$(DEPLOY_DIR)/usb_video"
	install -m 0600 files/usb-camera.pass "$(DEPLOY_DIR)/usb-camera.pass"
	tar -xJOf vendor/7z2606-linux-arm.tar.xz 7zzs > "$(DEPLOY_DIR)/7zzs"
	chmod 0755 "$(DEPLOY_DIR)/7zzs"
	tar -xJOf vendor/7z2606-linux-arm.tar.xz License.txt > "$(DEPLOY_DIR)/LICENSE-7zip"
