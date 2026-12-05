// C interface to NeuralAudio for the Rust side (src/plugins/nam.rs).
//
// Unlike the C API shipped with NeuralAudio, the Rust side reads the file
// (so it can name why a file is unreadable) and hands over its JSON text,
// and no C++ exception crosses the FFI boundary: loading errors are
// returned as text.

#include <algorithm>
#include <cmath>
#include <cstring>
#include <exception>
#include <string>

#include "NeuralAudio/NeuralModel.h"
#include "NeuralAudio/CompositeModel.h"

namespace
{
	void copy_error(const std::string& message, char* error, size_t error_len)
	{
		if (error == nullptr || error_len == 0)
			return;
		size_t len = std::min(message.size(), error_len - 1);
		std::memcpy(error, message.data(), len);
		error[len] = '\0';
	}
}

extern "C"
{
	// Load a model from the JSON text of a file (.nam, or keras
	// .json/.aidax: `extension` with its dot picks the format). Returns null
	// on failure, with the reason in `error`. Not real-time safe.
	NeuralAudio::NeuralModel* pb_nam_load(const char* data, size_t len, const char* extension,
		int sample_rate, int max_block, char* error, size_t error_len)
	{
		try
		{
			NeuralAudio::NeuralModelLoader loader;
			loader.SetDefaultMaxAudioBufferSize(max_block);
			loader.SetExternalSampleRate(sample_rate);

			nlohmann::json model_json = nlohmann::json::parse(data, data + len);
			NeuralAudio::NeuralModel* model = loader.CreateFromJson(model_json, extension);
			if (model == nullptr)
				copy_error("unsupported model file", error, error_len);
			return model;
		}
		catch (const nlohmann::json::exception& e)
		{
			copy_error(std::string("invalid model file: ") + e.what(), error, error_len);
		}
		catch (const std::exception& e)
		{
			copy_error(e.what(), error, error_len);
		}
		catch (...)
		{
			copy_error("unknown error", error, error_len);
		}
		return nullptr;
	}

	void pb_nam_free(NeuralAudio::NeuralModel* model)
	{
		delete model;
	}

	// `frames` must not exceed the max_block given at load time
	void pb_nam_process(NeuralAudio::NeuralModel* model, const float* input, float* output,
		size_t frames) noexcept
	{
		try
		{
			model->Process(input, output, frames);
		}
		catch (...)
		{
			// Silence rather than an abort (unwinding into Rust)
			std::memset(output, 0, frames * sizeof(float));
		}
	}

	// Sample rate the model was trained at (-1 if unknown)
	float pb_nam_sample_rate(NeuralAudio::NeuralModel* model)
	{
		return model->GetSampleRate();
	}

	// Level (dBu) of the signal that reached 0 dBFS on the interface the
	// capture was made with: `input_level_dbu` of a .nam file, `in_gain` of
	// a keras one. NAN when the file does not say: NeuralAudio then assumes
	// its default level, and calibrating such a model would only guess.
	float pb_nam_input_level_dbu(NeuralAudio::NeuralModel* model)
	{
		// NeuralAudio keeps the level only as the difference with the
		// interface level it was given (never set, so its default)
		float level = model->GetAudioInputLevelDBu() - model->GetRecommendedInputDBAdjustment();
		bool known = !model->GetMetadata("input_level_dbu").empty() || level != 12.0f;
		return known ? level : NAN;
	}

	// Gain (dB) bringing the output to a standard loudness, from the model
	// metadata (0 if unknown)
	float pb_nam_output_adjustment(NeuralAudio::NeuralModel* model)
	{
		return model->GetRecommendedOutputDBAdjustment();
	}

	// True for a packed A2 file (SlimmableContainer): it holds the capture
	// in several sizes, all loaded and prewarmed, so the quality can change
	// while playing. A single slimmable WaveNet rebuilds itself instead:
	// not real-time safe, left at full quality.
	bool pb_nam_has_quality(NeuralAudio::NeuralModel* model)
	{
		return dynamic_cast<NeuralAudio::ScalableCompositeModel*>(model) != nullptr;
	}

	// 0 (lightest) to 1 (full). Real-time safe on a model with
	// pb_nam_has_quality: it only switches the size used.
	void pb_nam_set_quality(NeuralAudio::NeuralModel* model, float quality) noexcept
	{
		try
		{
			model->SetQualityScaleFactor(quality);
		}
		catch (...)
		{
		}
	}
}
